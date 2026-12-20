use super::{Brain, Provider, Transport, http, response};
use serde_json::{Value, json};
use std::{
    thread,
    time::{Duration, Instant},
};

const SERVERS: [(&str, u16); 5] = [
    ("ollama", 11434),
    ("lmstudio", 1234),
    ("llamacpp", 8080),
    ("vllm", 8000),
    ("jan", 1337),
];

pub(crate) fn discover(pin: &str) -> Vec<Provider> {
    thread::scope(|scope| {
        let probes: Vec<_> = SERVERS
            .into_iter()
            .filter(|(name, _)| {
                pin.is_empty()
                    || pin
                        .split_once(':')
                        .is_some_and(|(server, _)| server == *name)
            })
            .map(|(name, port)| scope.spawn(move || probe(name, port)))
            .collect();
        let mut models: Vec<_> = probes
            .into_iter()
            .flat_map(|worker| worker.join().unwrap_or_default())
            .collect();
        // Keep server order stable between equivalent models.
        models.sort_by_key(|m| (!m.supports_vision(), rank(&m.model)));
        models
    })
}

fn rank(id: &str) -> u8 {
    let id = id.to_ascii_lowercase();
    if [
        "ui-tars", "uitars", "showui", "seeclick", "guiact", "os-atlas", "gta1", "gui-owl",
    ]
    .iter()
    .any(|s| id.contains(s))
    {
        0
    } else if [
        "-vl",
        "_vl",
        "vl-",
        "qwen3.5",
        "qwen3.6",
        "vision",
        "llava",
        "moondream",
        "gemma-3",
        "gemma3",
        "gemma-4",
        "gemma4",
        "minicpm-v",
        "pixtral",
        "internvl",
    ]
    .iter()
    .any(|s| id.contains(s))
        && !id.contains("gemma3:1b")
        && !id.contains("gemma-3-1b")
    {
        1
    } else {
        2
    }
}

fn has_vision(item: &Value) -> Option<bool> {
    if let Some(flags) = item["capabilities"].as_array() {
        return Some(
            flags
                .iter()
                .any(|value| value == "vision" || value == "image"),
        );
    }
    item["capabilities"]["vision"]
        .as_bool()
        .or_else(|| item["vision"].as_bool())
        .or_else(|| {
            item["modalities"]
                .as_array()
                .map(|a| a.iter().any(|x| x == "image"))
        })
}

/// An arbitrary OpenAI-compatible /models entry may be an embedding model,
/// reranker or image generator. Require positive chat/generation metadata
/// before considering a text-only model.
fn has_text_chat(item: &Value) -> bool {
    let flags = &item["capabilities"];
    item["type"] == "llm"
        || flags
            .as_array()
            .is_some_and(|values| values.iter().any(|v| v == "completion" || v == "chat"))
        || flags["chat"] == true
        || flags["completion"] == true
}

fn remote(item: &Value) -> bool {
    ["remote_host", "remote_model", "remoteHost", "remoteModel"]
        .iter()
        .any(|k| item[k].as_str().is_some_and(|s| !s.is_empty()))
        || item["remote"].as_bool() == Some(true)
        || ["key", "id", "name", "model"].iter().any(|field| {
            item[field]
                .as_str()
                .is_some_and(|s| s.to_ascii_lowercase().contains("cloud"))
        })
}

fn unsupported(item: &Value) -> bool {
    matches!(
        item["type"].as_str(),
        Some("embedding" | "embeddings" | "reranker")
    ) || item["capabilities"]
        .as_array()
        .is_some_and(|values| values.iter().any(|v| v == "embedding" || v == "reranking"))
}

fn probe(server: &str, port: u16) -> Vec<Provider> {
    let root = format!("http://127.0.0.1:{port}");
    let client = http(Duration::from_millis(700));
    let get = |path: &str| response(client.get(&format!("{root}{path}")).call()).ok();
    let listing = match server {
        "ollama" => get("/api/tags"),
        "lmstudio" => get("/api/v1/models")
            .filter(|v| v["models"].is_array())
            .or_else(|| get("/v1/models")),
        _ => get("/v1/models"),
    };
    let Some(listing) = listing else {
        return vec![];
    };
    let mut found = Vec::new();
    let end = Instant::now() + Duration::from_millis(1600);
    for item in listing["models"]
        .as_array()
        .or_else(|| listing["data"].as_array())
        .into_iter()
        .flatten()
        .take(128)
    {
        let Some(model) = ["key", "id", "model", "name"]
            .iter()
            .find_map(|field| item[field].as_str())
        else {
            continue;
        };
        let lower = model.to_ascii_lowercase();
        if model.trim().is_empty()
            || model.len() > 256
            || model.chars().any(char::is_control)
            || lower.contains("embed")
            || lower.contains("rerank")
            || remote(item)
            || unsupported(item)
        {
            continue;
        }
        let (vision, chat) = if server == "ollama" {
            if Instant::now() >= end {
                break;
            }
            let Ok(info) = response(
                client
                    .post(&format!("{root}/api/show"))
                    .send_json(json!({"model":model})),
            ) else {
                continue;
            };
            if remote(&info) || unsupported(&info) {
                continue;
            }
            (has_vision(&info), has_text_chat(&info))
        } else {
            (has_vision(item), has_text_chat(item))
        };
        let vision = vision.unwrap_or_else(|| rank(model) < 2);
        if !vision && !chat {
            continue;
        }
        found.push(Provider {
            id: format!("{server}:{model}"),
            model: model.into(),
            local: true,
            transport: Transport::Local { port, vision },
        });
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::mock;

    #[test]
    fn ollama_recognizes_local_text_and_vision_but_rejects_cloud_aliases() {
        let (port, requests) = mock(vec![
            json!({"models":[{"name":"remote-alias"},{"name":"qwen-vl:7b"},{"name":"qwen-vl:cloud"},{"name":"text"},{"name":"private","remote_host":"remote"}]}),
            json!({"remote_host":"remote","capabilities":["vision"]}),
            json!({"capabilities":["vision"]}),
            json!({"capabilities":["completion"]}),
        ]);
        let found = probe("ollama", port);
        assert_eq!(found.len(), 2);
        assert_eq!(found[0].id, "ollama:qwen-vl:7b");
        assert!(found[0].local && found[0].supports_vision());
        assert_eq!(found[1].id, "ollama:text");
        assert!(found[1].local && !found[1].supports_vision());
        let log = requests.join().unwrap();
        assert!(log[0].0.starts_with("GET /api/tags "));
        assert_eq!(log[2].1["model"], "qwen-vl:7b");
    }

    #[test]
    fn lmstudio_metadata_overrides_model_hint() {
        let (port, log) = mock(vec![json!({"models":[
            {"key":"unknown", "capabilities":{"vision":true}},
            {"key":"vision-disabled","capabilities":{"vision":false}}
        ]})]);
        let found = probe("lmstudio", port);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].id, "lmstudio:unknown");
        assert!(log.join().unwrap()[0].0.starts_with("GET /api/v1/models "));
    }

    #[test]
    fn local_text_sends_controls_without_images_or_credentials() {
        let (port, log) = mock(vec![
            json!({"models":[
                {"key":"text-small","type":"llm","capabilities":{"vision":false}},
                {"key":"alias","type":"llm","model":"foreign:cloud"},
                {"key":"alias2","type":"llm","remote":true},
                {"key":"index","type":"embedding","capabilities":{"chat":true}},
                {"key":"unknown"},
                {"key":"reranker","capabilities":["completion"]}
            ]}),
            json!({"choices":[{"message":{"content":"{\"action\":\"done\",\"summary\":\"Done\"}"}}]}),
        ]);
        let models = probe("lmstudio", port);
        assert_eq!(models.len(), 1);
        assert_eq!(models[0].id, "lmstudio:text-small");
        let model = models[0].for_session(true, false);
        assert!(!model.supports_vision());
        let obs = skyhand_core::Observation {
            app: "Editor".into(),
            png: vec![1, 2, 3],
            ..Default::default()
        };
        let reply = model.next("Which app is active?", &obs).unwrap();
        assert!(skyhand_core::Action::parse(&reply.text).is_ok());
        let requests = log.join().unwrap();
        let (headers, body) = &requests[1];
        assert!(headers.starts_with("POST /v1/chat/completions "));
        assert!(!headers.to_lowercase().contains("authorization:"));
        let msg = body["messages"][1]["content"].as_str().unwrap();
        assert!(msg.contains("Editor") && !msg.contains("png"));
        let raw = body.to_string();
        assert!(!raw.contains("image_url") && !raw.contains("AQID"));
    }

    #[test]
    fn generic_servers_use_vision_hint_only_when_metadata_missing() {
        for name in ["jan", "llamacpp", "vllm"] {
            let (port, log) = mock(vec![json!({"data":[{"id":"chat"},{"id":"Qwen3-VL:8b"}]})]);
            let found = probe(name, port);
            assert_eq!(found.len(), 1);
            assert_eq!(found[0].model, "Qwen3-VL:8b");
            assert!(log.join().unwrap()[0].0.starts_with("GET /v1/models "));
        }
        assert!(rank("UI-TARS") < rank("Qwen-VL"));
    }
}
