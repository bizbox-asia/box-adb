//! Recorded action steps and JSONL loading.

use std::fs;
use std::path::Path;

use serde_json::Value;

use crate::record::ui_target::UiTarget;

#[derive(Clone, Debug, PartialEq)]
pub struct ActionStep {
    pub argv: Vec<String>,
    pub target: Option<UiTarget>,
    pub ok: Option<bool>,
    pub ms: f64,
}

impl ActionStep {
    pub fn parse(line: &str) -> Result<Self, String> {
        let value: Value = serde_json::from_str(line).map_err(|e| format!("invalid action line: {e}"))?;
        let argv: Vec<String> = value
            .get("argv")
            .and_then(Value::as_array)
            .ok_or_else(|| "action line has no argv".to_owned())?
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect();
        if argv.is_empty() {
            return Err("action line has empty argv".to_owned());
        }
        Ok(Self {
            argv,
            target: value.get("target").and_then(UiTarget::from_json),
            ok: value.get("ok").and_then(Value::as_bool),
            ms: value.get("ms").and_then(Value::as_f64).unwrap_or(0.0),
        })
    }
}

pub fn load_steps(path: &Path) -> Result<Vec<ActionStep>, String> {
    let raw = fs::read_to_string(path).map_err(|e| format!("read {}: {e}", path.display()))?;
    let mut steps = Vec::new();
    for (index, line) in raw.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        steps.push(
            ActionStep::parse(line)
                .map_err(|e| format!("{}:{}: {e}", path.display(), index + 1))?,
        );
    }
    Ok(steps)
}
