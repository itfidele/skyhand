//! Limit generation to one well-formed decision. The desktop controller still
//! validates the decision and authorizes each individual native action.
use serde_json::{Value, json};
use skyhand_core::Observation;

fn variant(action: &str, args: &[(&str, Value)]) -> Value {
    let mut props = json!({"action":{"const":action}});
    let mut required = vec!["action"];
    for (key, spec) in args {
        props[*key] = spec.clone();
        if *key != "more" {
            required.push(key);
        }
    }
    json!({"type":"object","properties":props,"required":required,"additionalProperties":false})
}

pub(super) fn destination_format() -> Value {
    json!({"type":"json_schema","json_schema":{"name":"destination","strict":true,"schema":{
        "type":"object", "properties":{"service":{"type":"string"}},
        "required":["service"], "additionalProperties":false
    }}})
}

pub(super) fn response_format(obs: &Observation, goal: &str) -> Value {
    let string = || json!({"type":"string"});
    let mut options = vec![
        variant(
            "web_search",
            &[("query", string()), ("more", json!({"type":"boolean"}))],
        ),
        variant("open_app", &[("name", string())]),
        variant("clarify", &[("question", string())]),
        variant("done", &[("summary", string())]),
    ];
    if !obs.is_desktop() {
        let fields = obs.field_ids(goal);
        if !fields.is_empty() {
            options.push(variant(
                "fill_field",
                &[
                    ("id", json!({"enum":fields})),
                    ("text", string()),
                    ("submit", json!({"type":"boolean"})),
                    ("more", json!({"type":"boolean"})),
                ],
            ));
        }
        if obs.elements.iter().any(|e| !e.secure && !e.is_text_field()) {
            options.push(variant("click", &[("id", json!({"type":"integer"}))]));
        }
        let links: Vec<_> = obs
            .elements
            .iter()
            .filter(|e| e.is_link())
            .map(|e| e.id)
            .collect();
        if !links.is_empty() {
            options.push(variant(
                "open_result",
                &[("id", json!({"enum":links})), ("reason", string())],
            ));
        }
        options.extend([
            variant("key", &[("key", json!({"enum":["tab","shift+tab","escape","up","down","left","right","home","end","pageup","pagedown"]}))]),
            variant("scroll", &[("dy", json!({"type":"integer"}))]),
            variant("wait_for_change", &[]),
            variant("screenshot", &[]),
        ]);
    }
    json!({"type":"json_schema","json_schema":{"name":"desktop_action","strict":true,"schema":{"oneOf":options}}})
}
