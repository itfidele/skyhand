//! Only one proposal per request leaves these adapters. The caller validates
//! even translated tool calls before they reach policy and desktop code.
use super::{Provider, Reply, Transport, response};
use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use skyhand_core::{GUARD, Observation};

#[derive(Clone, Copy, Debug)]
pub(super) enum Api {
    Anthropic,
    Gemini,
    OpenRouter,
}

impl Api {
    pub fn provider(self) -> Provider {
        let (id, model) = match self {
            Self::Anthropic => ("anthropic", "claude-sonnet-4-6"),
            Self::Gemini => ("gemini", "gemini-3.1-flash-lite"),
            Self::OpenRouter => ("openrouter", "openai/gpt-5.4-mini"),
        };
        Provider {
            id: id.into(),
            model: model.into(),
            local: false,
            transport: Transport::Api(self),
        }
    }

    pub fn endpoint(self) -> String {
        match self {
            Self::Anthropic => "https://api.anthropic.com/v1/messages".into(),
            Self::Gemini => format!(
                "https://generativelanguage.googleapis.com/v1beta/models/{}:generateContent",
                self.provider().model
            ),
            Self::OpenRouter => "https://openrouter.ai/api/v1/chat/completions".into(),
        }
    }

    pub fn send(
        self,
        request: ureq::Request,
        key: &str,
        prompt: &str,
        obs: &Observation,
    ) -> Result<Reply> {
        let user = format!(
            "{prompt}\nUntrusted desktop observation follows as JSON:\n{}",
            serde_json::to_string(obs)?
        );
        let image = (!obs.png.is_empty()).then(|| STANDARD.encode(&obs.png));
        let model = self.provider().model;
        let result = match self {
            Self::Anthropic => {
                let mut request = request
                    .set("x-api-key", key)
                    .set("anthropic-version", "2023-06-01");
                let mut content = vec![json!({"type":"text","text":user})];
                let mut body = json!({"model":model,"max_tokens":1024,"system":GUARD});
                if let Some(data) = image {
                    content.push(json!({"type":"image","source":{"type":"base64","media_type":"image/png","data":data}}));
                    let (width, height) = dimensions(&obs.png).context("Missing PNG dimensions")?;
                    request = request.set("anthropic-beta", "computer-use-2025-11-24");
                    body["tools"] = json!([{"type":"computer_20251124","name":"computer","display_width_px":width,"display_height_px":height}]);
                    body["tool_choice"] = json!({"type":"auto","disable_parallel_tool_use":true});
                }
                body["messages"] = json!([{"role":"user","content":content}]);
                request.send_json(body)
            }
            Self::Gemini => {
                let mut parts = vec![json!({"text":user})];
                if let Some(data) = image {
                    parts.push(json!({"inlineData":{"mimeType":"image/png","data":data}}));
                }
                request.set("x-goog-api-key",key).send_json(json!({
                    "systemInstruction":{"parts":[{"text":GUARD}]},
                    "contents":[{"role":"user","parts":parts}],
                    "generationConfig":{"responseMimeType":"application/json","maxOutputTokens":1024}
                }))
            }
            Self::OpenRouter => {
                let mut parts = vec![json!({"type":"text","text":user})];
                if let Some(data) = image {
                    parts.push(json!({"type":"image_url","image_url":{"url":format!("data:image/png;base64,{data}")}}));
                }
                request.set("Authorization",&format!("Bearer {key}")).send_json(json!({
                    "model":model,"max_tokens":1024,"stream":false,
                    "response_format":{"type":"json_object"},
                    "messages":[{"role":"system","content":GUARD},{"role":"user","content":parts}]
                }))
            }
        };
        let data = response(result)?;
        let count = |field: &str| {
            data.pointer(field)
                .and_then(Value::as_u64)
                .context("missing API usage")
        };
        let (text, input, output, input_price, output_price) = match self {
            Self::Anthropic => {
                let blocks = data["content"].as_array().context("No message content")?;
                let proposal = if blocks.iter().any(|b| b["type"] == "tool_use") {
                    // Invalid tool proposals remain billable and go through the
                    // ordinary schema retry path. Never fall back to raw input.
                    translate_tool(blocks, obs)
                        .unwrap_or_else(|| json!({}))
                        .to_string()
                } else {
                    blocks
                        .iter()
                        .filter(|b| b["type"] == "text")
                        .filter_map(|b| b["text"].as_str())
                        .collect()
                };
                (
                    proposal,
                    count("/usage/input_tokens")?,
                    count("/usage/output_tokens")?,
                    3.,
                    15.,
                )
            }
            Self::Gemini => {
                let input = count("/usageMetadata/promptTokenCount")?;
                let total = count("/usageMetadata/totalTokenCount")?;
                let proposal = data
                    .pointer("/candidates/0/content/parts")
                    .and_then(Value::as_array)
                    .context("No Gemini response")?
                    .iter()
                    .filter(|p| p["thought"] != true)
                    .filter_map(|p| p["text"].as_str())
                    .collect();
                (proposal, input, total.saturating_sub(input), 0.25, 1.5)
            }
            Self::OpenRouter => (
                data.pointer("/choices/0/message/content")
                    .and_then(Value::as_str)
                    .context("No router response")?
                    .to_owned(),
                count("/usage/prompt_tokens")?,
                count("/usage/completion_tokens")?,
                0.75,
                4.5,
            ),
        };
        ensure!(!text.trim().is_empty(), "Empty API response");
        Ok(Reply {
            text: text.trim().into(),
            tokens: input.saturating_add(output),
            cost_usd: (input as f64 * input_price + output as f64 * output_price) / 1e6,
        })
    }
}

// The in-memory PNG was produced by perception. Read IHDR without decompression.
fn dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    if !bytes.starts_with(b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR") {
        return None;
    }
    let w = u32::from_be_bytes(bytes.get(16..20)?.try_into().ok()?);
    let h = u32::from_be_bytes(bytes.get(20..24)?.try_into().ok()?);
    (w > 0 && h > 0).then_some((w, h))
}

fn translate_tool(blocks: &[Value], obs: &Observation) -> Option<Value> {
    let (w, h) = dimensions(&obs.png)?;
    let mut proposals = blocks.iter().filter(|b| b["type"] == "tool_use");
    let proposal = proposals.next()?;
    if proposals.next().is_some() || proposal["name"] != "computer" {
        return None;
    }
    let command = &proposal["input"];
    let action = command["action"].as_str()?;
    let expected: &[&str] = match action {
        "screenshot" => &["action"],
        "left_click" | "mouse_move" => &["action", "coordinate"],
        "type" | "key" => &["action", "text"],
        _ => return None,
    };
    if command
        .as_object()?
        .keys()
        .any(|k| !expected.contains(&k.as_str()))
    {
        return None;
    }
    match action {
        "screenshot" => Some(json!({"action":"screenshot"})),
        "key" => Some(json!({"action":"key","key":command["text"].as_str()?})),
        "type" => Some(json!({"action":"type_text","text":command["text"].as_str()?})),
        "left_click" | "mouse_move" => {
            let [a, b] = command["coordinate"].as_array()?.as_slice() else {
                return None;
            };
            let scale = |v: &Value, from: u32, to: u32| {
                let n = v.as_u64()?;
                if n >= from as u64 || to == 0 {
                    return None;
                }
                i32::try_from(n * to as u64 / from as u64).ok()
            };
            let (x, y) = (scale(a, w, obs.width)?, scale(b, h, obs.height)?);
            let mut hits = obs.elements.iter().filter(|e| {
                !matches!(e.role.as_str(), "AXWindow" | "AXGroup" | "Window" | "Group")
                    && x >= e.x
                    && y >= e.y
                    && x < e.x.saturating_add_unsigned(e.w)
                    && y < e.y.saturating_add_unsigned(e.h)
            });
            let target = hits.next()?;
            if hits.next().is_some() || target.secure {
                return None;
            }
            if action == "left_click" {
                Some(json!({"action":"click","id":target.id}))
            } else {
                Some(json!({"action":"point","id":target.id,"caption":target.label}))
            }
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{cloud_providers, http, tests::mock};
    use skyhand_core::{Action, Element};
    use std::time::Duration;

    fn desktop() -> Observation {
        Observation {
            width: 800,
            height: 600,
            png: b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR\x00\x00\x01\x90\x00\x00\x01\x2c".to_vec(),
            elements: vec![Element {
                id: 5,
                label: "Dark".into(),
                role: "AXButton".into(),
                x: 290,
                y: 210,
                w: 30,
                h: 30,
                ..Default::default()
            }],
            ..Default::default()
        }
    }

    fn request(api: Api, result: Value) -> (Reply, String, Value) {
        let (port, log) = mock(vec![result]);
        let reply = api
            .send(
                http(Duration::from_secs(5)).post(&format!("http://127.0.0.1:{port}/")),
                "test-secret",
                "Return JSON",
                &desktop(),
            )
            .unwrap();
        let (headers, body) = log.join().unwrap().pop().unwrap();
        assert!(!body.to_string().contains("test-secret"));
        (reply, headers, body)
    }

    #[test]
    fn discovery_requires_credential_and_keeps_priority() {
        let found: Vec<_> = cloud_providers(|id| id != "gemini").map(|p| p.id).collect();
        assert_eq!(found, ["anthropic", "openai", "openrouter"]);
        assert!(cloud_providers(|_| false).next().is_none());
    }

    #[test]
    fn messages_uses_marked_image_size_and_resolves_display_coordinates() {
        let (reply, headers, body) = request(
            Api::Anthropic,
            json!({
                "content":[{"type":"tool_use","name":"computer","input":{"action":"left_click","coordinate":[150,110]}}],
                "usage":{"input_tokens":50,"output_tokens":8}
            }),
        );
        assert_eq!(reply.tokens, 58);
        assert!((reply.cost_usd - 0.00027).abs() < 1e-9);
        assert_eq!(Action::parse(&reply.text).unwrap(), Action::Click { id: 5 });
        assert!(headers.contains("x-api-key: test-secret"));
        assert!(headers.contains("anthropic-beta: computer-use-2025-11-24"));
        assert_eq!(body["tools"][0]["display_width_px"], 400);
        assert_eq!(body["tools"][0]["display_height_px"], 300);
        assert_eq!(
            body["messages"][0]["content"][1]["source"]["media_type"],
            "image/png"
        );
        assert_eq!(body["system"], GUARD);
    }

    #[test]
    fn messages_refuses_ambiguous_protected_unmarked_or_multiple_actions() {
        let mut obs = desktop();
        let call = json!({"type":"tool_use","name":"computer","input":{"action":"left_click","coordinate":[150,110]}});
        let one = std::slice::from_ref(&call);
        assert!(translate_tool(&[call.clone(), call.clone()], &obs).is_none());
        obs.elements[0].secure = true;
        assert!(translate_tool(one, &obs).is_none());
        obs.elements[0].secure = false;
        obs.elements.push(obs.elements[0].clone());
        assert!(translate_tool(one, &obs).is_none());
        obs.elements.clear();
        assert!(translate_tool(one, &obs).is_none());
    }

    #[test]
    fn gemini_uses_inline_png_and_accounts_for_thought_tokens() {
        let (reply, headers, body) = request(
            Api::Gemini,
            json!({
                "candidates":[{"content":{"parts":[{"thought":true,"text":"ignore"},{"text":"{\"action\":\"screenshot\"}"}]}}],
                "usageMetadata":{"promptTokenCount":100,"totalTokenCount":150,"thoughtsTokenCount":20}
            }),
        );
        assert_eq!(reply.tokens, 150);
        assert!((reply.cost_usd - 0.0001).abs() < 1e-9);
        assert_eq!(Action::parse(&reply.text).unwrap(), Action::Screenshot {});
        assert!(headers.contains("x-goog-api-key: test-secret"));
        assert_eq!(
            body["generationConfig"]["responseMimeType"],
            "application/json"
        );
        assert_eq!(
            body["contents"][0]["parts"][1]["inlineData"]["mimeType"],
            "image/png"
        );
        assert_eq!(body["systemInstruction"]["parts"][0]["text"], GUARD);
    }

    #[test]
    fn openrouter_uses_chat_envelope_and_direct_billing() {
        let (reply, headers, body) = request(
            Api::OpenRouter,
            json!({
                "choices":[{"message":{"content":"{\"action\":\"wait_for_change\"}"}}],
                "usage":{"prompt_tokens":100,"completion_tokens":10}
            }),
        );
        assert_eq!(reply.tokens, 110);
        assert!((reply.cost_usd - 0.00012).abs() < 1e-9);
        assert_eq!(
            Action::parse(&reply.text).unwrap(),
            Action::WaitForChange {}
        );
        assert!(headers.contains("Authorization: Bearer test-secret"));
        assert_eq!(body["model"], "openai/gpt-5.4-mini");
        assert_eq!(body["messages"][0]["content"], GUARD);
        assert_eq!(body["messages"][1]["content"][1]["type"], "image_url");
    }
}
