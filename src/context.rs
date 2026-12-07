use crate::{git, linked, mem, paths, rules, tasks};
use anyhow::Result;
use serde_json::{Value, json};

pub(crate) struct Options<'a> {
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

    let selected = options
        .linked
        .requested()
        .then(|| options.linked.resolve(directory))
        .transpose()?;
    let roots = selected
        .as_ref()
        .map(|s| {
            s.targets
                .iter()
                .map(|repo| repo.root.clone())
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let mut matched = rules::match_across_with(
        root,
        &[],
        options.changes,
        rules::MatchOptions {
            include_body: options.include_body,
            best_effort_git: true,
            linked: options.linked,
            ..Default::default()
        },
    )?;
    result["changedFiles"] = if let Some(projects) = matched["projects"].as_array() {
        json!(
            projects
                .iter()
                .map(|project| json!({"root": project["root"], "files": project["targets"]}))
                .collect::<Vec<_>>()
        )
    } else {
        matched["targets"].clone()
    };
    if let Some(fields) = matched.as_object_mut() {
        fields.remove("skippedRepos");
        fields.remove("warnings");
    }
    result["matchedRules"] = matched;

    let mut open = tasks::list_selected(directory, Some("open"), false, options.linked)?;
    result["openTasks"] = if open.is_object() {
        open["items"].take()
    } else {
        open
    };
    if options.sessions != 0 {
        result["recentSessions"] = json!(mem::sessions_with_scope(
            directory,
            &roots,
            None,
            options.sessions,
            true,
            mem::MemoryScope {
                locked_root: options.linked.locked_root,
                ..Default::default()
            },
        )?);
    }
    if options.hotspots != 0 {
        result["hotspots"] = json!(git::hotspots(directory, 100, options.hotspots));
    }
    if let Some(selected) = selected {
        linked::note_skips(&mut result, &selected);
    }
    Ok(result)
}
