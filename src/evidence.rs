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
    #[serde(skip_serializing_if = "Vec::is_empty")]
    open_questions: Vec<Question>,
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

#[derive(Serialize)]
struct Question {
    text: String,
    resolved: bool,
}

impl Handoff {
    pub(crate) fn unresolved(&self) -> usize {
        self.open_questions.iter().filter(|q| !q.resolved).count()
    }
}

// Only named sections contribute structured task data. A shorter fence or
// a different delimiter inside a code example cannot end the example.
pub(crate) fn checklist(spec: &str) -> Handoff {
    enum Section {
        Other,
        Handoff,
        Questions,
        Acceptance,
    }
    let mut next = Vec::new();
    let mut result = Handoff::default();
    let mut section = Section::Other;
    let mut fence: Option<&str> = None;
    for line in spec.lines().map(trim) {
        if let Some(marker) = fence {
            if line.starts_with(marker)
                && line
                    .trim_start_matches(marker.as_bytes()[0] as char)
                    .trim()
                    .is_empty()
            {
                fence = None;
            }
            continue;
        }
        if line.starts_with("```") || line.starts_with("~~~") {
            let rest = line.trim_start_matches(line.as_bytes()[0] as char);
            fence = Some(&line[..line.len() - rest.len()]);
            continue;
        }
        if let Some(heading) = line.strip_prefix("## ") {
            section = match heading.trim().to_ascii_lowercase().as_str() {
                "handoff" | "交接" => Section::Handoff,
                "open questions" | "待决问题" => Section::Questions,
                "acceptance criteria" | "验收标准" | "验收条件" => Section::Acceptance,
                _ => Section::Other,
            };
            continue;
        }
        match section {
            Section::Handoff => {
                next.push(line);
                continue;
            }
            Section::Other => continue,
            _ => {}
        }
        let Some((mark, item)) = line.strip_prefix("- [").and_then(|s| s.split_once("] ")) else {
            continue;
        };
        if !matches!(mark, " " | "x" | "X") {
            continue;
        }
        if matches!(section, Section::Questions) {
            result.open_questions.push(Question {
                text: trim(item).to_owned(),
                resolved: mark != " ",
            });
            continue;
        }
        let (text, gate) = item
            .strip_suffix(']')
            .and_then(|s| s.rsplit_once("[gate:"))
            .map_or((item, None), |(text, gate)| {
                (text, Some(trim(gate).to_owned()))
            });
        result.criteria.push(Criterion {
            text: trim(text).to_owned(),
            checked: mark != " ",
            gate,
        });
    }
    result.handoff = next.join("\n").trim().to_owned();
    result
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
    Ok(Handoff {
        last_verification: previous(root, &dir.join(RECEIPT))?,
        ..checklist(spec)
    })
}

pub(crate) struct Acceptance {
    path: std::path::PathBuf,
    criteria: Vec<Criterion>,
    pub(crate) unresolved: usize,
}

pub(crate) fn acceptance(root: &Path, dir: &Path, recording: bool) -> Result<Acceptance> {
    let path = dir.join(RECEIPT);
    if recording {
        previous(root, &path)?;
    }
    let spec = dir.join("spec.md");
    paths::check_write(root, &spec)?;
    let parsed = if spec.try_exists()? {
        checklist(&read_text(&spec)?)
    } else {
        Handoff::default()
    };
    Ok(Acceptance {
        path,
        unresolved: parsed.unresolved(),
        criteria: parsed.criteria,
    })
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn questions_are_separate_from_acceptance_and_ignore_examples() {
        let task = checklist(
            "## OPEN questions\n- Use `- [ ]` here\n- [ ] Which API? [gate:example]\n\
             ````md\n```\n## Acceptance Criteria\n- [ ] fake\n````\n\
             - [x] Decided\n## 待决问题\n- [X] 已决定\n~~~md\n## Open Questions\n- [ ] hidden\n~~~\n\
             ## 验收条件\n- [ ] Test [gate:rust]\n## 交接\nNext\n## Other\n- [ ] ignore",
        );
        assert_eq!(task.unresolved(), 1);
        assert_eq!(
            json!(task),
            json!({
                "openQuestions":[
                    {"text":"Which API? [gate:example]","resolved":false},
                    {"text":"Decided","resolved":true},
                    {"text":"已决定","resolved":true}
                ],
                "criteria":[{"text":"Test","checked":false,"gate":"rust"}],
                "handoff":"Next"
            })
        );
        assert_eq!(json!(checklist("## Other\n- [ ] text")), json!({}));
    }
}
