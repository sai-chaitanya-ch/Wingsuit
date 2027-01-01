//! Persistent local reusable workflows (`~/.wingsuit/workflows.json`) with
//! safe `{{param}}` placeholder extraction and substitution.
//!
//! Security rules:
//! - Local-only JSON file; never stores API keys or credentials.
//! - Atomic write (`.tmp` + rename).
//! - Capped at `MAX_WORKFLOWS` (32) and `MAX_STEPS` (16).
//! - Parameter values only substitute into `{{name}}` slots; they never create new
//!   permission grants or bypass Drive confirmations / Private App scope.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use wingsuit_client_core::consent;

pub const MAX_WORKFLOWS: usize = 32;
pub const MAX_NAME_CHARS: usize = 80;
pub const MAX_PROMPT_CHARS: usize = 600;
pub const MAX_STEPS: usize = 16;
pub const MAX_STEP_CHARS: usize = 300;
pub const MAX_PARAM_VALUE_CHARS: usize = 500;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Workflow {
    pub id: String,
    pub name: String,
    pub mode: String,
    #[serde(default)]
    pub target_app: Option<String>,
    pub prompt: String,
    #[serde(default)]
    pub steps: Vec<String>,
    #[serde(default)]
    pub params: Vec<String>,
    pub created_ms: u64,
    pub updated_ms: u64,
}

pub fn workflows_path() -> Option<PathBuf> {
    Some(consent::home_dir()?.join(".wingsuit").join("workflows.json"))
}

/// Extract unique valid `{{param}}` placeholder names in order of appearance.
pub fn extract_params(prompt: &str, steps: &[String]) -> Vec<String> {
    let mut found = Vec::new();
    let mut scan = |text: &str| {
        let mut rest = text;
        while let Some(start) = rest.find("{{") {
            let after = &rest[start + 2..];
            let Some(end) = after.find("}}") else {
                break;
            };
            let name = after[..end].trim();
            if is_valid_param_name(name) && !found.iter().any(|p| p == name) {
                found.push(name.to_string());
            }
            rest = &after[end + 2..];
        }
    };
    scan(prompt);
    for s in steps {
        scan(s);
    }
    found
}

fn is_valid_param_name(name: &str) -> bool {
    let mut chars = name.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    first.is_ascii_alphabetic() && name.len() <= 32 && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// Substitute `{{param}}` slots with caller-supplied values, rejecting missing or oversized inputs.
pub fn bind_prompt(wf: &Workflow, values: &BTreeMap<String, String>) -> Result<String, String> {
    let mut out = wf.prompt.clone();
    for p in &wf.params {
        let Some(raw) = values.get(p) else {
            return Err(format!("Missing required workflow input: {p}"));
        };
        let v = raw.trim();
        if v.is_empty() {
            return Err(format!("Workflow input '{p}' cannot be empty."));
        }
        if v.chars().count() > MAX_PARAM_VALUE_CHARS {
            return Err(format!(
                "Workflow input '{p}' exceeds {MAX_PARAM_VALUE_CHARS} characters."
            ));
        }
        let token = format!("{{{{{p}}}}}");
        out = out.replace(&token, v);
    }
    Ok(out)
}

/// Validate and normalize a workflow before saving.
pub fn validate_workflow(mut wf: Workflow) -> Result<Workflow, String> {
    wf.name = wf.name.trim().to_string();
    wf.prompt = wf.prompt.trim().to_string();
    if wf.name.is_empty() || wf.name.chars().count() > MAX_NAME_CHARS {
        return Err(format!("Workflow name must be 1–{MAX_NAME_CHARS} characters."));
    }
    if wf.prompt.is_empty() || wf.prompt.chars().count() > MAX_PROMPT_CHARS {
        return Err(format!("Workflow task prompt must be 1–{MAX_PROMPT_CHARS} characters."));
    }
    wf.mode = match wf.mode.trim().to_ascii_lowercase().as_str() {
        "guide" => "guide".into(),
        "background" => "background".into(),
        "drive" => "drive".into(),
        _ => "dry-run".into(),
    };
    wf.target_app = wf.target_app.map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
    wf.steps = wf
        .steps
        .into_iter()
        .map(|s| s.trim().chars().take(MAX_STEP_CHARS).collect::<String>())
        .filter(|s| !s.is_empty())
        .take(MAX_STEPS)
        .collect();
    if wf.id.trim().is_empty() {
        return Err("Workflow id cannot be empty.".into());
    }
    wf.params = extract_params(&wf.prompt, &wf.steps);
    Ok(wf)
}

pub fn load_from(path: &Path) -> Vec<Workflow> {
    let Ok(raw) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    let Ok(items) = serde_json::from_str::<Vec<Workflow>>(&raw) else {
        return Vec::new();
    };
    items.into_iter().take(MAX_WORKFLOWS).collect()
}

pub fn save_all_to(path: &Path, items: &[Workflow]) -> Result<(), String> {
    if items.len() > MAX_WORKFLOWS {
        return Err(format!("At most {MAX_WORKFLOWS} workflows are supported."));
    }
    if let Some(parent) = path.parent() {
        consent::create_private_dir(parent).map_err(|e| format!("cannot create workflows folder: {e}"))?;
    }
    let json = serde_json::to_string_pretty(items).map_err(|e| format!("serialize workflows: {e}"))?;
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, json).map_err(|e| format!("write temp workflows: {e}"))?;
    std::fs::rename(&tmp, path).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        format!("commit workflows file: {e}")
    })
}

pub fn upsert_in(path: &Path, wf: Workflow) -> Result<Vec<Workflow>, String> {
    let clean = validate_workflow(wf)?;
    let mut items = load_from(path);
    if let Some(existing) = items.iter_mut().find(|w| w.id == clean.id) {
        let created = existing.created_ms;
        *existing = Workflow {
            created_ms: created,
            ..clean
        };
    } else {
        if items.len() >= MAX_WORKFLOWS {
            return Err(format!(
                "At most {MAX_WORKFLOWS} workflows are supported. Delete one first."
            ));
        }
        items.insert(0, clean);
    }
    save_all_to(path, &items)?;
    Ok(items)
}

pub fn delete_from(path: &Path, id: &str) -> Result<Vec<Workflow>, String> {
    let mut items = load_from(path);
    let before = items.len();
    items.retain(|w| w.id != id);
    if items.len() == before {
        return Err("Workflow not found.".into());
    }
    save_all_to(path, &items)?;
    Ok(items)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extract_and_bind_params_strictly() {
        let params = extract_params(
            "Open {{app}} and search {{query}} for {{query}}",
            &["Verify {{result}}".into()],
        );
        assert_eq!(params, vec!["app", "query", "result"]);

        let wf = validate_workflow(Workflow {
            id: "wf-1".into(),
            name: "Search docs".into(),
            mode: "guide".into(),
            target_app: None,
            prompt: "Search {{query}} in {{app}}".into(),
            steps: vec![],
            params: vec![],
            created_ms: 1,
            updated_ms: 1,
        })
        .unwrap();
        assert_eq!(wf.params, vec!["query", "app"]);

        let mut vals = BTreeMap::new();
        vals.insert("query".into(), "quarterly report".into());
        assert!(bind_prompt(&wf, &vals).is_err(), "missing param must fail");

        vals.insert("app".into(), "Edge".into());
        assert_eq!(bind_prompt(&wf, &vals).unwrap(), "Search quarterly report in Edge");
    }

    #[test]
    fn upsert_reload_and_delete_round_trip() {
        let dir = std::env::temp_dir().join(format!("wingsuit-wf-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("workflows.json");

        let wf = Workflow {
            id: "wf-a".into(),
            name: "Open Notepad".into(),
            mode: "dry-run".into(),
            target_app: Some("Notepad".into()),
            prompt: "open notepad".into(),
            steps: vec![r#"open "notepad""#.into()],
            params: vec![],
            created_ms: 10,
            updated_ms: 10,
        };
        let list = upsert_in(&path, wf).unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(load_from(&path)[0].name, "Open Notepad");

        let updated = Workflow {
            id: "wf-a".into(),
            name: "Open Notepad Fast".into(),
            mode: "guide".into(),
            target_app: None,
            prompt: "open {{target}}".into(),
            steps: vec![],
            params: vec![],
            created_ms: 99,
            updated_ms: 20,
        };
        let list2 = upsert_in(&path, updated).unwrap();
        assert_eq!(list2[0].created_ms, 10, "created_ms preserved on update");
        assert_eq!(list2[0].params, vec!["target"]);

        let after_del = delete_from(&path, "wf-a").unwrap();
        assert!(after_del.is_empty());
        assert!(delete_from(&path, "missing").is_err());

        let _ = std::fs::remove_dir_all(&dir);
    }
}
