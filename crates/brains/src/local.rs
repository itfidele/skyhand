use super::{Provider, Transport, http, response};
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

pub(crate) fn discover() -> Vec<Provider> {
    thread::scope(|scope| {
        let probes = SERVERS.map(|(name, port)| scope.spawn(move || probe(name, port)));
        let mut models: Vec<_> = probes
            .into_iter()
            .flat_map(|worker| worker.join().unwrap_or_default())
            .collect();
        // Keep server order stable between equivalent models.
        models.sort_by_key(|m| rank(&m.model));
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

fn remote(item: &Value) -> bool {
    ["remote_host", "remote_model", "remoteHost", "remoteModel"]
        .iter()
        .any(|k| item[k].as_str().is_some_and(|s| !s.is_empty()))
        || item["remote"].as_bool() == Some(true)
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
        if model.is_empty()
            || model.len() > 256
            || model.chars().any(char::is_control)
            || model.to_ascii_lowercase().contains("cloud")
            || remote(item)
            || item["type"] == "embedding"
        {
            continue;
        }
        let vision = if server == "ollama" {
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
            if remote(&info) {
                continue;
            }
            has_vision(&info)
        } else {
            has_vision(item)
        };
        if !vision.unwrap_or_else(|| rank(model) < 2) {
            continue;
        }
        found.push(Provider {
            id: format!("{server}:{model}"),
            model: model.into(),
            local: true,
            transport: Transport::Local(port),
        });
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::mock;

    #[test]
    fn ollama_rejects_cloud_aliases_and_non_vision() {
        let (port, requests) = mock(vec![
            json!({"models":[{"name":"remote-alias"},{"name":"qwen-vl:7b"},{"name":"qwen-vl:cloud"},{"name":"text"},{"name":"private","remote_host":"remote"}]}),
            json!({"remote_host":"remote","capabilities":["vision"]}),
            json!({"capabilities":["vision"]}),
            json!({"capabilities":["completion"]}),
        ]);
        let found = probe("ollama", port);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].id, "ollama:qwen-vl:7b");
        assert!(found[0].local);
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
