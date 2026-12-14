//! Project-owned checklists and compact historical results. Never infer a
//! manual decision from command output or use a saved run to pass a new one.
use crate::paths::{self, read_text, relative, trim};
use anyhow::Result;
use chrono::{SecondsFormat, Utc};
use serde::Serialize;
use serde_json::{Value, json};
use std::{fs, path::Path};

#[derive(Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Handoff {
    #[serde(skip_serializing_if = "String::is_empty")]
    handoff: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    criteria: Vec<Criterion>,
    #[serde(skip_serializing_if = "Option::is_none")]
    last_verification: Option<Value>,
}

#[derive(Serialize)]
struct Criterion {
    text: String,
    checked: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    gate: Option<String>,
}

// Only checklist entries inside the task's acceptance section have meaning.
// Free-form prose, non-goals and checklists elsewhere are left to the author.
fn checklist(spec: &str) -> (Vec<Criterion>, String) {
    let mut next = Vec::new();
    let mut handoff = false;
    let mut result = Vec::new();
    let mut inside = false;
    let mut fenced = false;
    for line in spec.lines().map(trim) {
        if line.starts_with("```") || line.starts_with("~~~") {
            fenced = !fenced;
            continue;
        }
        if fenced {
            continue;
        }
        if let Some(heading) = line.strip_prefix("## ") {
            handoff = heading.eq_ignore_ascii_case("Handoff") || heading == "交接";
            inside = heading.eq_ignore_ascii_case("Acceptance Criteria")
                || matches!(heading, "验收标准" | "验收条件");
            continue;
        }
        if handoff {
            next.push(line);
        }
        if !inside {
            continue;
        }
        let Some((mark, item)) = line.strip_prefix("- [").and_then(|s| s.split_once("] ")) else {
            continue;
        };
        if !matches!(mark, " " | "x" | "X") {
            continue;
        }
        let (text, gate) = item
            .strip_suffix(']')
            .and_then(|s| s.rsplit_once("[gate:"))
            .map_or((item, None), |(text, gate)| {
                (text, Some(trim(gate).to_owned()))
            });
        result.push(Criterion {
            text: trim(text).to_owned(),
            checked: mark != " ",
            gate,
        });
    }
    (result, next.join("\n").trim().to_owned())
}

const RECEIPT: &str = "keel-verification.json";
const FORMAT: &str = "keel.verification/v1";

fn previous(root: &Path, path: &Path) -> Result<Option<Value>> {
    paths::check_write(root, path)?;
    if !path.try_exists()? {
        return Ok(None);
    }
    let value: Value = serde_json::from_slice(&fs::read(path)?)?;
    anyhow::ensure!(
        value["format"] == FORMAT,
        "Unrecognized task verification file: {}",
        paths::display(path)
    );
    Ok(Some(value))
}

pub(crate) fn handoff(root: &Path, dir: &Path, spec: &str) -> Result<Handoff> {
    let (criteria, handoff) = checklist(spec);
    let last_verification = previous(root, &dir.join(RECEIPT))?;
    Ok(Handoff {
        criteria,
        handoff,
        last_verification,
    })
}

pub(crate) struct Acceptance {
    path: std::path::PathBuf,
    criteria: Vec<Criterion>,
}

pub(crate) fn acceptance(root: &Path, dir: &Path, recording: bool) -> Result<Acceptance> {
    let path = dir.join(RECEIPT);
    if recording {
        previous(root, &path)?;
    }
    let spec = dir.join("spec.md");
    paths::check_write(root, &spec)?;
    let criteria = if spec.try_exists()? {
        checklist(&read_text(&spec)?).0
    } else {
        Vec::new()
    };
    Ok(Acceptance { path, criteria })
}

impl Acceptance {
    pub fn checklist(&self) -> Value {
        let unchecked = self
            .criteria
            .iter()
            .filter(|c| !c.checked && c.gate.is_none())
            .count();
        let gates = self
            .criteria
            .iter()
            .filter_map(|c| c.gate.as_ref())
            .collect::<Vec<_>>();
        let mut summary =
            json!({"criteria":self.criteria.len(), "unchecked":unchecked, "gateReferences":gates});
        if self.criteria.is_empty() || unchecked != 0 || !gates.is_empty() {
            summary["note"] = json!(
                "Task status is not verification. Review the checklist and latest recorded run in task show."
            );
        }
        summary
    }

    pub fn attach(self, root: &Path, report: &mut Value, record: bool) -> Result<()> {
        let mut results = std::collections::BTreeMap::new();
        for (i, repo) in report["repos"].as_array().into_iter().flatten().enumerate() {
            let alias = if i == 0 {
                "self"
            } else {
                repo["name"].as_str().unwrap()
            };
            for gate in repo["gates"].as_array().into_iter().flatten() {
                let name = gate["name"].as_str().unwrap();
                let key = format!("{alias}:{name}");
                let state = if gate["passed"] == true {
                    "passed"
                } else {
                    "failed"
                };
                results
                    .entry(key)
                    .and_modify(|s| *s = "ambiguous")
                    .or_insert(state);
            }
        }
        let checks: Vec<_> = self
            .criteria
            .iter()
            .map(|item| {
                let state = if let Some(gate) = &item.gate {
                    let key = if gate.contains(':') {
                        gate.clone()
                    } else {
                        format!("self:{gate}")
                    };
                    results.get(&key).copied().unwrap_or("not_run")
                } else if item.checked {
                    "manual"
                } else {
                    "pending"
                };
                json!({"criterion":item,"state":state})
            })
            .collect();
        let complete = report["passed"] == true
            && !checks.is_empty()
            && checks
                .iter()
                .all(|row| matches!(row["state"].as_str(), Some("passed" | "manual")));
        report["acceptance"] = json!({"complete":complete, "items":checks});
        if record {
            let evidence = json!({
                "format":FORMAT,
                "recordedAt": Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true),
                "passed":report["passed"],"coverage":report["coverage"],
                "selection":report["repos"][0]["selection"],"executionSource":"worktree",
                "gates":results, "acceptance":report["acceptance"], "skippedRepos":report["skippedRepos"]
            });
            let replace = previous(root, &self.path)?.is_some();
            paths::write_bytes(
                &self.path,
                format!("{}\n", serde_json::to_string_pretty(&evidence)?).as_bytes(),
                replace,
            )?;
            report["recorded"] = json!(relative(root, &self.path));
        }
        Ok(())
    }
}
