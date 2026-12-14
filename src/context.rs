use crate::{config, git, linked, mem, paths, repos, rules, tasks};
use anyhow::Result;
use serde_json::{Value, json};

pub(crate) struct Options<'a> {
    pub paths: &'a [String],
    pub task: Option<&'a str>,
    pub memory_policy: &'a str,
    pub changes: Option<git::Changes<'a>>,
    pub linked: linked::Options<'a>,
    pub include_body: bool,
    pub sessions: usize,
    pub hotspots: usize,
}

pub(crate) fn collect(root: &paths::RootSelection, options: Options<'_>) -> Result<Value> {
    let directory = &root.path;
    let mut result = json!({
        "root": paths::display(directory),
        "rootFallback": root.fallback,
        "openTasks": [],
        "changedFiles": [],
        "matchedRules": {"root": paths::display(directory), "rootFallback": root.fallback, "targets": [], "matched": []},
        "recentSessions": [],
        "hotspots": [],
    });
    // An unmarked working directory has no project authority. Do not turn
    // a cold-start summary in HOME into an all-sessions scan.
    if root.fallback {
        return Ok(result);
    }

    let task_refs = if let Some(id) = options.task {
        let mut task = json!(tasks::show(directory, id)?);
        // The full living spec remains available through task show.
        task.as_object_mut().unwrap().remove("spec");
        result["task"] = task;
        tasks::task_repos(directory, id)?
    } else {
        Vec::new()
    };
    let selected = options.linked.with_task(directory, &task_refs)?;
    let planned =
        repos::group_rule_paths(options.paths, directory, true, options.linked.locked_root)?
            .into_iter()
            .next()
            .map(|group| group.paths)
            .unwrap_or_default();
    if !planned.is_empty() {
        result["plannedFiles"] = json!(planned);
    }
    let mut projects = Vec::new();
    let mut changed = Vec::new();
    let mut open = Vec::new();
    let mut recommendations = Vec::new();
    let mut overlaps = Vec::new();
    for (index, repo) in selected.targets.iter().enumerate() {
        let root = &repo.root;
        let mut files = match options
            .changes
            .map(|mode| git::changed_files(root, mode))
            .transpose()
        {
            Ok(paths) => paths.unwrap_or_default(),
            Err(e) if e.is::<git::NoWorktree>() => Default::default(),
            Err(e) => return Err(e),
        };
        changed.push(json!({"root":paths::display(root),"files":files}));
        if index == 0 {
            files.extend(planned.iter().cloned());
        }
        let files: Vec<_> = files.into_iter().collect();
        let matched = rules::matching_with_body(root, &files, true, options.include_body)?;
        let mut per_file = std::collections::BTreeMap::<String, Vec<&str>>::new();
        for rule in &matched {
            for file in rules::matching_files(&rule.paths, &files)? {
                per_file.entry(file).or_default().push(&rule.id);
            }
        }
        for (file, ids) in per_file.iter().filter(|(_, ids)| ids.len() > 1) {
            overlaps.push(json!({"repo":repo.name,"file":file,"rules":ids}));
        }
        if index == 0 && options.hotspots != 0 {
            let risks = git::related_hotspots(root, &planned, &files, options.hotspots);
            let mut review = Vec::new();
            for risk in &risks {
                if risk.fix_touches < 2 || !files.contains(&risk.file) {
                    continue;
                }
                let ids = per_file.get(&risk.file).cloned().unwrap_or_default();
                let gates: Vec<_> = matched
                    .iter()
                    .filter(|r| ids.contains(&r.id.as_str()))
                    .flat_map(|r| &r.lifecycle.verified_by)
                    .collect();
                review.push(json!({"file":risk.file,"fixTouches":risk.fix_touches,"rules":ids,"verifiedBy":gates,
                    "suggestion":"Review recent fixes for a missing regression check."}));
            }
            if !review.is_empty() {
                result["reviewCandidates"] = json!(review);
            }
            result["hotspots"] = json!(risks);
        }
        let config = config::load(root)?;
        if !files.is_empty() || options.task.is_some() {
            let mut gates = Vec::new();
            for gate in &config.gates {
                if (gate.paths.is_empty()
                    || gate.required
                    || rules::matches_paths(&gate.paths, &files)?)
                    && crate::plan::supported(gate)
                {
                    gates.push(gate.name.as_str());
                }
            }
            recommendations.push(json!({"repo":repo.name,"gates":gates}));
            if index == 0 {
                for contract in &config.contracts {
                    if rules::matches_paths(&contract.changes, &files)? {
                        let gates: Vec<_> = contract
                            .verify
                            .iter()
                            .map(|(repo, gate)| format!("{repo}:{gate}"))
                            .collect();
                        recommendations.push(json!({"contract":contract.name, "gates":gates}));
                    }
                }
            }
        }
        projects.push(json!({"root":paths::display(root),"rootFallback":false,"targets":files,"matched":matched}));
        for record in tasks::list(root, Some("open"), false)? {
            let mut row = json!(record);
            if options.linked.requested() || selected.targets.len() > 1 {
                row["repo"] = json!(repo.name);
                row["root"] = json!(paths::display(root));
            }
            if let Some(updated) = row["updatedAt"]
                .as_str()
                .and_then(|v| chrono::DateTime::parse_from_rfc3339(v).ok())
            {
                let age = (chrono::Utc::now() - updated.to_utc()).num_days();
                if age >= 14 {
                    row["reviewHint"] = json!(format!(
                        "Task metadata last updated {age} days ago. Confirm the spec is still current."
                    ));
                }
            }
            open.push(row);
        }
    }
    if !recommendations.is_empty() {
        result["recommendedChecks"] = json!(recommendations);
    }
    if !overlaps.is_empty() {
        result["overlappingRules"] = json!(overlaps);
    }
    result["openTasks"] = json!(open);
    if selected.targets.len() > 1 {
        result["changedFiles"] = json!(changed);
        result["matchedRules"] = json!({"projects":projects});
    } else {
        result["changedFiles"] = changed[0]["files"].take();
        result["matchedRules"] = projects.remove(0);
    }
    if options.sessions != 0 {
        let roots = match options.memory_policy {
            "project" => Vec::new(),
            "linked" => {
                let allowed = repos::resolve(directory, &[], true, options.linked.locked_root)?;
                selected
                    .targets
                    .iter()
                    .filter(|t| allowed.targets.iter().any(|a| a.root == t.root))
                    .map(|t| t.root.clone())
                    .collect()
            }
            _ if options.linked.requested() || !task_refs.is_empty() => {
                selected.targets.iter().map(|t| t.root.clone()).collect()
            }
            _ => Vec::new(),
        };
        result["recentSessions"] = json!(mem::sessions_with_scope(
            directory,
            &roots,
            None,
            options.sessions,
            true,
            mem::MemoryScope {
                locked_root: options.linked.locked_root,
                restricted: options.memory_policy != "all",
                ..Default::default()
            },
        )?);
    }
    linked::note_skips(&mut result, &selected);
    Ok(result)
}
