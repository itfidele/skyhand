//! Saved workflows: short lists of local commands you can replay by name.

use crate::commands::{local, validate, without_command_prefix, Step, MAX_STEPS, MAX_TEXT};
use regex::Regex;
use serde_json::{Map, Value};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

pub const CONTROL_NAME_MAX: usize = 96;
pub const NAME_MAX: usize = 48;

fn re(p: &str) -> Regex {
    Regex::new(p).expect("valid pattern")
}

fn request(text: &str) -> String {
    without_command_prefix(text.trim())
}

pub fn is_workflow(text: &str) -> bool {
    static W: LazyLock<Regex> = LazyLock::new(|| re(r"(?i)^(?:(?:run|save|delete)\s+workflow|list\s+workflows)\b"));
    W.is_match(&request(text))
}

fn json(text: &str) -> Result<Value, String> {
    serde_json::from_str(text).map_err(|_| "Check the workflow JSON.".to_string())
}

pub struct Compiled {
    pub steps: Vec<Step>,
    pub fields: Vec<String>,
}

pub fn compile(lines: &Value) -> Result<Compiled, String> {
    let lines = match lines.as_array() {
        Some(a) if !a.is_empty() && a.len() <= MAX_STEPS => a,
        _ => return Err(format!("Expected 1–{MAX_STEPS} workflow steps.")),
    };
    static TARGET: LazyLock<Regex> = LazyLock::new(|| re(r"(?is)^(click|wait for|expect) (.+)$"));
    static FIELD: LazyLock<Regex> = LazyLock::new(|| re(r"(?i)^\{\{([a-z][a-z0-9_]{0,31})\}\}$"));
    static BRACE: LazyLock<Regex> = LazyLock::new(|| re(r"[{}]"));
    let mut fields: Vec<String> = Vec::new();
    let mut steps = Vec::new();
    for line in lines {
        let line = match line.as_str() {
            Some(l) if l.encode_utf16().count() <= MAX_TEXT => l,
            _ => return Err("Expected a local command.".into()),
        };
        let command = line.trim();
        if command.eq_ignore_ascii_case("wait") {
            steps.push(Step::new("wait"));
            continue;
        }
        let target = TARGET.captures(command);
        let mut step = match &target {
            Some(c) => Step::with_text(&c[1].to_lowercase(), c[2].trim()),
            None => local(command, "auto", crate::PLATFORM).ok_or("Unknown workflow step.")?,
        };
        let field = FIELD.captures(step.text.as_deref().unwrap_or("")).map(|c| c[1].to_string());
        match field {
            Some(f) if target.is_some() || step.action == "type" => {
                if !fields.contains(&f) {
                    fields.push(f.clone());
                }
                step.field = Some(f);
            }
            _ if step.action == "type" || BRACE.is_match(line) => {
                return Err("Use a separate input such as type {{query}}.".into());
            }
            _ => {}
        }
        if target.is_none() {
            let mut one = [step.clone()];
            validate(&mut one)?;
            let field = step.field.take();
            step = one[0].clone();
            step.field = field;
        }
        steps.push(step);
    }
    Ok(Compiled { steps, fields })
}

pub fn bind(c: &Compiled, argument: Option<&str>, single: Option<&str>) -> Result<Vec<Step>, String> {
    let fields = &c.fields;
    let expected = || {
        if fields.is_empty() {
            "This workflow takes no inputs.".to_string()
        } else {
            format!("Expected inputs · {}", fields.join(", "))
        }
    };
    let inputs: Map<String, Value> = if let Some(s) = single {
        if fields.len() != 1 {
            return Err(expected());
        }
        let mut m = Map::new();
        m.insert(fields[0].clone(), Value::String(s.into()));
        m
    } else if let Some(a) = argument {
        match json(a)? {
            Value::Object(m) => m,
            _ => return Err(expected()),
        }
    } else {
        Map::new()
    };
    let ok = inputs.len() == fields.len()
        && fields.iter().all(|k| {
            matches!(inputs.get(k), Some(Value::String(v)) if !v.trim().is_empty() && v.encode_utf16().count() <= MAX_TEXT)
        });
    if !ok {
        return Err(expected());
    }
    c.steps
        .iter()
        .map(|s| {
            let mut step = s.clone();
            if let Some(f) = step.field.take() {
                step.text = inputs.get(&f).and_then(Value::as_str).map(String::from);
            }
            if ["click", "wait for", "expect"].contains(&step.action.as_str()) {
                if let Some(t) = &step.text {
                    if t.trim().is_empty() || t.chars().count() > CONTROL_NAME_MAX {
                        return Err(format!("Expected a control name up to {CONTROL_NAME_MAX} characters."));
                    }
                }
            }
            Ok(step)
        })
        .collect()
}

pub fn file(directory: &Path) -> PathBuf {
    directory.join("workflows.json")
}

fn load(file: &Path) -> Result<Map<String, Value>, String> {
    if !file.exists() {
        return Ok(Map::new());
    }
    let text = std::fs::read_to_string(file).map_err(|_| "Check the saved workflows.".to_string())?;
    match json(&text)? {
        Value::Object(m) => Ok(m),
        _ => Err("Check the saved workflows.".into()),
    }
}

/// Write to a fresh file next to it, then swap it in, so a crash never leaves half a file.
fn save(file: &Path, workflows: &Map<String, Value>) -> Result<(), String> {
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("Could not save workflows: {e}"))?;
    }
    let next = file.with_extension(format!("json.{}.tmp", std::process::id()));
    let body = serde_json::to_string(workflows).unwrap_or_default();
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let result = (|| {
        use std::io::Write;
        let mut f = opts.open(&next)?;
        f.write_all(body.as_bytes())?;
        f.sync_all()?;
        std::fs::rename(&next, file)
    })();
    let _ = std::fs::remove_file(&next);
    result.map_err(|e| format!("Could not save workflows: {e}"))
}

pub enum Outcome {
    /// A message to show; nothing to run.
    Message(String),
    /// Steps to run, in order.
    Run(Vec<Step>),
}

pub fn workflow(text: &str, directory: &Path) -> Result<Outcome, String> {
    let line = request(text);
    let file = file(directory);
    let mut workflows = load(&file)?;
    static LIST: LazyLock<Regex> = LazyLock::new(|| re(r"(?i)^list\s+workflows(?:,?\s+please)?$"));
    if LIST.is_match(&line) {
        let mut names: Vec<&String> = workflows.keys().collect();
        names.sort();
        let list = names.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(", ");
        return Ok(Outcome::Message(if list.is_empty() { "No saved workflows".into() } else { list }));
    }
    static MATCH: LazyLock<Regex> = LazyLock::new(|| {
        re(r"(?is)^(save|delete|run)\s+workflow\s+([a-z][a-z0-9 -]*?)(?: (?:with (.+)|([\[{].*)))?$")
    });
    let c = MATCH.captures(&line).ok_or("Check the workflow name and arguments.")?;
    let verb = c[1].to_lowercase();
    let single = c.get(3).map(|m| m.as_str());
    let argument = c.get(4).map(|m| m.as_str());
    static SPACES: LazyLock<Regex> = LazyLock::new(|| re(r"\s+"));
    let name = SPACES.replace_all(&c[2].trim().to_lowercase(), "-").to_string();
    static NAME: LazyLock<Regex> = LazyLock::new(|| re(&format!("^[a-z][a-z0-9-]{{0,{}}}$", NAME_MAX - 1)));
    if !NAME.is_match(&name) {
        return Err("Use a short workflow name with letters, numbers or hyphens.".into());
    }
    let exists = workflows.contains_key(&name);
    if verb == "save" {
        if exists {
            return Err("This workflow already exists.".into());
        }
        let lines = json(argument.unwrap_or(""))?;
        let compiled = compile(&lines)?;
        workflows.insert(name.clone(), lines);
        save(&file, &workflows)?;
        let mut parts = vec![name];
        parts.extend(compiled.fields);
        return Ok(Outcome::Message(format!("Saved {}", parts.join(" · "))));
    }
    if !exists {
        return Err("Workflow not found.".into());
    }
    if verb == "delete" {
        if single.is_some() || argument.is_some() {
            return Err("Specify only a workflow name.".into());
        }
        workflows.remove(&name);
        save(&file, &workflows)?;
        return Ok(Outcome::Message(format!("Deleted {name}")));
    }
    let compiled = compile(&workflows[&name])?;
    Ok(Outcome::Run(bind(&compiled, argument, single)?))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn save_list_run_delete() {
        let dir = std::env::temp_dir().join(format!("skyhand-wf-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let m = |r: Result<Outcome, String>| match r {
            Ok(Outcome::Message(s)) => s,
            Ok(Outcome::Run(steps)) => format!("run {}", steps.len()),
            Err(e) => format!("error {e}"),
        };
        assert_eq!(m(workflow("list workflows", &dir)), "No saved workflows");
        assert_eq!(
            m(workflow(r#"save workflow Search Web ["open browser", "press primary+l", "type {{query}}", "press enter"]"#, &dir)),
            "Saved search-web · query"
        );
        assert_eq!(m(workflow("list workflows", &dir)), "search-web");
        assert_eq!(m(workflow("run workflow search web with cats", &dir)), "run 4");
        assert_eq!(m(workflow("run workflow search web", &dir)), "error Expected inputs · query");
        assert_eq!(m(workflow("delete workflow search-web", &dir)), "Deleted search-web");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
