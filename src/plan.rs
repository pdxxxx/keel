//! Resolve the primary checkout's one-hop obligations once. The scheduler and
//! preview consume the same gate selection; neither infers dependencies from Git.
use crate::{config, git, linked, paths, repos, rules, tasks};
use anyhow::{Result, ensure};
use serde::Serialize;
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum OutputMode {
    Compact,
    Full,
    FailuresOnly,
}

#[derive(Default)]
pub(crate) struct Request<'a> {
    pub names: &'a [&'a str],
    pub mode: Option<git::Changes<'a>>,
    pub output_mode: Option<OutputMode>,
    pub jobs: Option<config::Jobs>,
    pub fail_fast: bool,
    pub preview: bool,
    pub record: bool,
    pub task: Option<&'a str>,
}

#[derive(Default)]
pub(crate) struct Obligations {
    pub primary: PathBuf,
    primary_files: Option<Vec<String>>,
    contract_only: HashSet<PathBuf>,
    forced: HashMap<PathBuf, BTreeMap<String, Vec<String>>>,
    required: HashSet<PathBuf>,
    pub missing: Vec<String>,
    pub triggers: Vec<Value>,
    narrowed: bool,
}

fn files(root: &Path, request: &Request<'_>) -> Result<Option<Vec<String>>> {
    request
        .mode
        .filter(|_| request.names.is_empty())
        .map(|mode| git::changed_files(root, mode).map(|paths| paths.into_iter().collect()))
        .transpose()
}

pub(crate) fn resolve(
    root: &Path,
    links: linked::Options<'_>,
    request: &Request<'_>,
) -> Result<(repos::RepoSelection, Obligations)> {
    ensure!(
        !request.record || (request.task.is_some() && !request.preview),
        "Recording requires a task and an actual run, not a plan"
    );
    let refs = request
        .task
        .map(|id| tasks::task_repos(root, id))
        .transpose()?
        .unwrap_or_default();
    let mut selected = links.with_task(root, &refs)?;
    let primary = selected.targets[0].root.clone();
    let config = config::load(&primary)?;
    let mut obligations = Obligations {
        primary: primary.clone(),
        ..Default::default()
    };
    // An explicit gate subset is deliberately narrow. It must not start a
    // command in another repository merely because a contract was configured.
    if !request.names.is_empty() {
        obligations.narrowed = !config.required_repos.is_empty() || !config.contracts.is_empty();
        for alias in config.required_repos {
            if selected.skipped_repos.contains(&alias) {
                obligations.missing.push(alias);
            }
        }
        return Ok((selected, obligations));
    }
    let mut targets: BTreeMap<String, BTreeMap<String, Vec<String>>> = BTreeMap::new();
    for alias in config.required_repos {
        targets.entry(alias).or_default();
    }
    if !config.contracts.is_empty() {
        obligations.primary_files = files(&primary, request)?;
    }
    for contract in config.contracts {
        let matched = match &obligations.primary_files {
            None => Vec::new(),
            Some(paths) => {
                let hits = rules::matching_files(&contract.changes, paths)?;
                if hits.is_empty() {
                    continue;
                }
                hits
            }
        };
        obligations
            .triggers
            .push(json!({"name":contract.name, "matchedFiles":matched}));
        for (alias, gate) in contract.verify {
            targets
                .entry(alias)
                .or_default()
                .entry(gate)
                .or_default()
                .push(contract.name.clone());
        }
    }
    for (alias, gates) in targets {
        let target = if alias == "self" {
            selected.targets[0].clone()
        } else {
            let resolved = repos::resolve_with_task(
                &primary,
                &[],
                false,
                std::slice::from_ref(&alias),
                links.locked_root,
            )?;
            if !resolved.skipped_repos.is_empty() {
                if !selected.skipped_repos.contains(&alias) {
                    selected.skipped_repos.push(alias.clone());
                }
                obligations.missing.push(alias);
                continue;
            }
            resolved
                .targets
                .into_iter()
                .last()
                .expect("primary always present")
        };
        if !selected.targets.iter().any(|r| r.root == target.root) {
            if !gates.is_empty() {
                obligations.contract_only.insert(target.root.clone());
            }
            selected.targets.push(target.clone());
        }
        obligations.required.insert(target.root.clone());
        let forced = obligations.forced.entry(target.root).or_default();
        for (gate, names) in gates {
            forced.entry(gate).or_default().extend(names);
        }
    }
    Ok((selected, obligations))
}

#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Explanation {
    pub selection: String,
    pub execution_source: &'static str,
    pub selected: Vec<Value>,
    pub skipped_details: Vec<Value>,
    pub uncovered: Vec<String>,
    pub gaps: Vec<Value>,
    pub executed: usize,
    pub coverage: &'static str,
}

impl Explanation {
    pub fn ready(&self) -> bool {
        !self.gaps.iter().any(|gap| gap["required"] == true)
    }

    pub fn finish(&mut self, count: usize, incomplete: bool) {
        self.coverage = if count == 0 {
            "none"
        } else if incomplete || !self.gaps.is_empty() || !self.uncovered.is_empty() {
            "partial"
        } else {
            "complete"
        };
    }
}

pub(crate) struct Prepared {
    pub gates: Vec<config::Gate>,
    pub jobs: usize,
    pub skipped: Option<Vec<String>>,
    pub explanation: Explanation,
}

pub(crate) fn supported(gate: &config::Gate) -> bool {
    gate.os.as_ref().is_none_or(|platforms| {
        platforms.iter().any(|os| {
            os == std::env::consts::OS
                || (os == "unix" && matches!(std::env::consts::OS, "linux" | "macos"))
        })
    })
}

pub(crate) fn prepare(
    root: &Path,
    request: &Request<'_>,
    obligations: &Obligations,
) -> Result<Prepared> {
    let config = config::load(root)?;
    let names = request.names;
    ensure!(
        names.iter().all(|n| !paths::trim(n).is_empty()),
        "Gate names must not be blank"
    );
    let missing: Vec<_> = names
        .iter()
        .copied()
        .filter(|n| !config.gates.iter().any(|g| g.name == *n))
        .collect();
    ensure!(
        missing.is_empty(),
        "Unknown verification gate(s): {}",
        missing.join(", ")
    );
    let only = obligations.contract_only.contains(root);
    let forced = obligations.forced.get(root);
    let changes = if only {
        None
    } else if root == obligations.primary && obligations.primary_files.is_some() {
        obligations.primary_files.clone()
    } else {
        files(root, request)?
    };
    let mut explanation = Explanation {
        execution_source: "worktree",
        selection: if only {
            "contract".into()
        } else if !names.is_empty() {
            "explicit".into()
        } else {
            match request.mode {
                None => "all".into(),
                Some(git::Changes::Working) => "git".into(),
                Some(git::Changes::Staged) => "staged".into(),
                Some(git::Changes::Base(base)) => format!("base:{base}"),
                Some(git::Changes::Head) => "head".into(),
            }
        },
        ..Default::default()
    };
    if explanation.selection == "staged" {
        explanation.gaps.push(json!({"reason":"staged_filter_only","message":"Staged paths select gates. Commands read the working tree, not an index snapshot."}));
    }
    if let Some(forced) = forced {
        for (gate, contracts) in forced {
            if !config.gates.iter().any(|g| g.name == *gate) {
                explanation.gaps.push(json!({"gate":gate,"contracts":contracts,"reason":"missing_gate","required":true}));
            }
        }
    }
    let mut skipped = changes.as_ref().map(|_| Vec::new());
    let mut gates = Vec::new();
    let mut covered = HashSet::new();
    for mut gate in config.gates {
        let contracts = forced.and_then(|m| m.get(&gate.name));
        let required = gate.required || contracts.is_some();
        let matches = rules::matching_files(&gate.paths, changes.as_deref().unwrap_or_default())?;
        let excluded = !names.is_empty() && !names.contains(&gate.name.as_str());
        let skip = if excluded {
            Some("not_requested")
        } else if only && !required {
            Some("outside_contract")
        } else if !supported(&gate) {
            Some("platform_mismatch")
        } else if !required && changes.is_some() && !gate.paths.is_empty() && matches.is_empty() {
            Some("no_matching_changes")
        } else {
            None
        };
        if let Some(reason) = skip {
            let item = json!({"gate":gate.name,"reason":reason,"required":required});
            if required || reason == "platform_mismatch" {
                explanation.gaps.push(item.clone());
            }
            explanation.skipped_details.push(item);
            if !excluded {
                skipped.get_or_insert_with(Vec::new).push(gate.name);
            }
            continue;
        }
        let reason = if contracts.is_some() {
            "contract"
        } else if gate.required {
            "required"
        } else if !names.is_empty() {
            "explicit"
        } else if changes.is_none() {
            "full"
        } else if gate.paths.is_empty() {
            "global"
        } else {
            "path_match"
        };
        covered.extend(matches.iter().cloned());
        let mut item =
            json!({"name":gate.name,"reason":reason,"matchedFiles":matches,"required":required});
        if let Some(contracts) = contracts {
            item["contracts"] = json!(contracts);
            gate.env.insert(
                "KEEL_CONTRACT_ROOT".into(),
                paths::display(&obligations.primary),
            );
        }
        explanation.selected.push(item);
        gates.push(gate);
    }
    if let Some(paths) = changes {
        explanation.uncovered = paths
            .into_iter()
            .filter(|path| !covered.contains(path))
            .collect();
    }
    if gates.is_empty() {
        explanation.gaps.push(
            json!({"reason":"no_selected_gates","required":obligations.required.contains(root)}),
        );
    } else if !names.is_empty() && (!explanation.skipped_details.is_empty() || obligations.narrowed)
    {
        explanation.gaps.push(json!({"reason":"explicit_subset"}));
    }
    let jobs = request.jobs.unwrap_or(config.jobs).resolve(gates.len());
    Ok(Prepared {
        gates,
        jobs,
        skipped,
        explanation,
    })
}
