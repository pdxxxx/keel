mod output;

use crate::config::Jobs;
pub use crate::mcp_root::McpRoots;
use crate::paths::{self, RootSelection, trim};
use crate::{context, context_client, git, linked, mem, repos, rules, tasks, verify};
use anyhow::{Result, anyhow, bail};
use serde::Serialize;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::io::{self, BufRead, Write};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
    mpsc,
};

const PROTOCOL_VERSION: &str = "2024-11-05";

fn tool(name: &str, description: &str, mut properties: Value, required: &[&str]) -> Value {
    properties["root"] = json!({"type": "string", "description": "Absolute path to the target repository (or any directory inside it). Always pass this whenever known so a shared or aggregated MCP server targets the right repository."});
    let mut schema =
        json!({"type": "object", "properties": properties, "additionalProperties": false});
    if !required.is_empty() {
        schema["required"] = json!(required);
    }
    json!({"name": name, "description": description, "inputSchema": schema})
}

fn tools(policy: &str) -> Value {
    let scopes = match policy {
        "project" => vec!["project"],
        "linked" => vec!["project", "linked"],
        _ => vec!["project", "linked", "all"],
    };
    let scope = json!({"type":"string", "enum":scopes, "default":policy});
    let repos = json!({"type":"array","items":{"type":"string","minLength":1},"description":"Repositories by configured alias or a path relative to the target root."});
    let include_linked = json!({"type":"boolean","description":"Include directly configured and IDE-advertised repositories."});
    let include_worktrees = json!({"type":"boolean","default":true,"description":"Include sessions from sibling Git worktrees in scope."});
    let source = json!({"type":"string", "enum":mem::SOURCES, "description":"Filter by memory source; use keel for .keel tasks and rules. Omit to include all sources."});
    json!({"tools": [
        tool("keel_rules_list", "List all engineering rules, invariants, and ADRs in .keel/rules/.", json!({}), &[]),
        tool("keel_rules_match", "Match scoped engineering invariants for target repository paths or current git changes.", json!({
            "paths": {"type": "array", "items": {"type": "string"}, "description": "Repository-relative paths, or absolute paths grouped by their repositories when no root is pinned."},
            "git": {"type": "boolean", "description": "If true, include current git changed files."},
            "includeLinked": include_linked, "repos": repos,
            "includeBody": {"type":"boolean","default":false,"description":"Include the rule text after frontmatter."},
            "includeGlobal": {"type": "boolean", "description": "Include global rules with no path filter (default true)."}
        }), &[]),
        tool("keel_rules_check", "Validate frontmatter, IDs, and severities of all .keel/rules/ files.", json!({
            "stale": {"type":"boolean", "description":"Check unmatched paths and rule hygiene."}
        }), &[]),
        tool("keel_task_list", "List lightweight task specs under .keel/tasks/.", json!({
            "status": {"type": "string", "enum": ["open", "done"]}, "includeArchived": {"type": "boolean"}, "includeLinked": include_linked, "repos": repos
        }), &[]),
        tool("keel_task_create", "Create a lightweight task directory with spec.md and meta.json.", json!({
            "title": {"type": "string"}, "slug": {"type": "string"}, "repos": repos
        }), &["title"]),
        tool("keel_task_show", "Read a task's metadata, spec.md, questions, acceptance criteria and handoff, optionally by repository-qualified ID.", json!({"id": {"type": "string"}, "includeLinked": include_linked, "repos": repos}), &["id"]),
        tool("keel_verify", "Run configured deterministic verification gates from .keel/config.yaml.", json!({
            "gates": {"type": "array", "items": {"type": "string"}, "description": "Optional subset of gate names to run."},
            "outputMode": {"type":"string","enum":["compact","full","failures-only"],"description":"Reduce output, show the configured uncompressed tail, or suppress routine success output. All modes keep gate results."},
            "plan":{"type":"boolean","description":"Preview the selection without running gates."},
            "record":{"type":"boolean","description":"Save a compact verification record for task."},
            "failFast": {"type": "boolean"},
            "jobs": {"oneOf":[{"type":"integer","minimum":1},{"const":"auto"}]},
            "git": {"type":"boolean", "description":"Filter by uncommitted changes unless gate names are supplied."},
            "staged": {"type":"boolean","description":"Select by staged paths; commands run in the working tree."}, "base": {"type":"string"},
            "linked": include_linked, "repos": repos, "task": {"type":"string"}
        }), &[]),
        tool("keel_mem_search", "Search across local AI coding transcripts and repository Keel task/rule artifacts.", json!({
            "semantic": {"type":"boolean","default":false},
            "noSync": {"type":"boolean","default":false,"description":"Skip pre-query synchronization and use the cached snapshot."},
            "query": {"type":"string"}, "source": source, "limit": {"type": "number"}, "scope": scope, "repos": repos, "includeWorktrees": include_worktrees,
            "since": {"type":"string"}, "role": {"type":"string","enum":["user","assistant","artifact"]}, "perSession": {"type":"integer","minimum":1,"default":1},
            "intent":{"type":"string","enum":["history","current"],"default":"history"},
            "excludeSession": {"type": "string", "description": "Exclude a session by full ID, ID suffix, or part of its transcript filename stem."},
            "includeActive": {"type": "boolean", "default": false, "description": "Ignore environment-based session exclusions; still apply excludeSession."}
        }), &["query"]),
        tool("keel_mem_sessions", "List recent local AI coding sessions and repository artifacts.", json!({
            "source": source, "limit": {"type": "number"}, "scope":scope, "repos": repos, "includeWorktrees": include_worktrees
        }), &[]),
        tool("keel_mem_show", "Read a memory session by full ID or unique suffix. For linked results, pass the result's root.", json!({
            "sessionId":{"type":"string"}, "scope":scope, "includeWorktrees":include_worktrees,
            "limit":{"type":"integer","minimum":1,"default":30},
            "around":{"type":"integer","minimum":1,"description":"1-based turn from a hit."},
            "before":{"type":"integer","minimum":0}, "after":{"type":"integer","minimum":0}
        }), &["sessionId"]),
        tool("keel_rules_add", "Create or replace a scoped engineering rule.", json!({"id":{"type":"string"},"summary":{"type":"string"},"severity":{"type":"string","enum":["invariant","guideline","adr"]},"paths":{"type":"array","items":{"type":"string"}},"body":{"type":"string"},"force":{"type":"boolean"}}), &["id","summary"]),
        tool("keel_task_update", "Update a task status or link/unlink repositories. The done response includes distillHint and, for unresolved decisions, openQuestionsHint.", json!({"id":{"type":"string"},"action":{"type":"string","enum":["done","reopen","archive","link","unlink"]},"repos":repos}), &["id","action"]),
        tool("keel_hotspots", "Rank existing project files by recent changes and bugfix commits.", json!({"commits":{"type":"integer","minimum":1,"default":100},"limit":{"type":"integer","minimum":1,"default":10}}), &[]),
        tool("keel_rules_show", "Read a rule by exact ID including its full body.", json!({"id":{"type":"string"}}), &["id"]),
        tool("keel_context", "Read open tasks, current changes, matched rules, related sessions, and Git hotspots in one call. Supply task for questions, acceptance criteria and handoff.", json!({
            "git":{"type":"boolean","default":true},
            "includeLinked":include_linked, "repos":repos,
            "includeBody":{"type":"boolean","default":true},
            "paths":{"type":"array","items":{"type":"string","minLength":1}}, "task":{"type":"string"},
            "sessionLimit":{"type":"integer","minimum":0,"default":5},
            "hotspotLimit":{"type":"integer","minimum":0,"default":5}
        }), &[]),
        tool("keel_code_search", "Always search during indexing. Merge the remote baseline with current worktree changes; never wait for ready. Auto allows up to 50s for retrieval.", json!({
            "noSync": {"type":"boolean","default":false,"description":"Do not upload. Still query the cached snapshot and search local edits."},
            "deep": {"type":"boolean","default":false,"description":"Allow longer model planning and reranking (up to 120s); mutually exclusive with lexical."},
            "query":{"type":"string"}, "limit":{"type":"integer","minimum":0,"default":8},
            "maxChars":{"type":"integer","minimum":0}, "includeLinked":include_linked, "repos":repos,
            "paths":{"type":"array","items":{"type":"string"}},
            "lexical":{"type":"boolean","description":"Skip model planning and reranking (up to 8s); mutually exclusive with deep."}
        }), &["query"]),
        tool("keel_code_status", "Read opt-in remote context indexing status.", json!({}), &[])
    ]})
}

fn text(message: String, is_error: bool) -> Value {
    let mut result = json!({"content": [{"type": "text", "text": message}]});
    if is_error {
        result["isError"] = Value::Bool(true);
    }
    result
}

fn payload(value: impl Serialize, is_error: bool) -> Result<Value> {
    Ok(text(serde_json::to_string_pretty(&value)?, is_error))
}

// Reject malformed selectors before performing the requested operation.
// All list-valued tool arguments in the catalog are arrays of nonblank strings.
fn validate_arguments(name: &str, args: &Value) -> Result<()> {
    static CATALOG: std::sync::LazyLock<Value> = std::sync::LazyLock::new(|| tools("all"));
    let Some(tool) = CATALOG["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["name"] == name)
    else {
        bail!("Unknown tool: {name}");
    };
    let schema = &tool["inputSchema"];
    for key in schema["required"].as_array().into_iter().flatten() {
        required(args, key.as_str().unwrap())?;
    }
    let Some(fields) = args.as_object() else {
        bail!("Expected tool arguments to be an object");
    };
    for (key, value) in fields {
        let field = &schema["properties"][key];
        let valid = match field["type"].as_str() {
            Some("array") => value.as_array().is_some_and(|a| {
                a.iter()
                    .all(|v| v.as_str().is_some_and(|s| !trim(s).is_empty()))
            }),
            Some("boolean") => value.is_boolean(),
            Some("number") => value.is_number(),
            Some("integer") => value.as_u64().is_some_and(|n| {
                n >= field["minimum"].as_u64().unwrap_or(0) && usize::try_from(n).is_ok()
            }),
            Some("string") => value.is_string(),
            _ => key == "jobs" && field.get("oneOf").is_some(), // Deserialized by Jobs.
        };
        anyhow::ensure!(valid, "Invalid {key} for {name}");
        // Source and action use the core's more specific diagnostics.
        if !matches!(
            key.as_str(),
            "source" | "action" | "severity" | "role" | "scope"
        ) && let Some(choices) = field["enum"].as_array()
        {
            anyhow::ensure!(choices.contains(value), "Invalid {key} for {name}");
        }
    }
    Ok(())
}

fn strings<'args>(args: &'args Value, field: &str) -> Vec<&'args str> {
    args[field]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect()
}

fn repo_selectors(args: &Value) -> Result<Vec<String>> {
    let Some(raw) = args.get("repos") else {
        return Ok(Vec::new());
    };
    let values = raw
        .as_array()
        .ok_or_else(|| anyhow!("Invalid repos: expected an array of nonempty strings"))?;
    values
        .iter()
        .map(|value| {
            value
                .as_str()
                .filter(|value| !trim(value).is_empty())
                .map(str::to_owned)
                .ok_or_else(|| anyhow!("Invalid repos: expected an array of nonempty strings"))
        })
        .collect()
}

fn verify_mode(args: &Value) -> Result<Option<git::Changes<'_>>> {
    let base = optional_string(args, "base")?;
    let working = args["git"] == true;
    let staged = args["staged"] == true;
    anyhow::ensure!(
        u8::from(working) + u8::from(staged) + u8::from(base.is_some()) <= 1,
        "Specify at most one of git, staged or base"
    );
    Ok(if working {
        Some(git::Changes::Working)
    } else if staged {
        Some(git::Changes::Staged)
    } else {
        base.map(git::Changes::Base)
    })
}

fn required<'args>(args: &'args Value, field: &str) -> Result<&'args str> {
    args[field]
        .as_str()
        .filter(|value| !trim(value).is_empty())
        .ok_or_else(|| anyhow!("Missing required string argument: {field}"))
}

fn optional_string<'a>(args: &'a Value, name: &str) -> Result<Option<&'a str>> {
    args.get(name)
        .map(|value| {
            value
                .as_str()
                .ok_or_else(|| anyhow!("Invalid {name}: expected a string"))
        })
        .transpose()
}

fn bool_arg(args: &Value, key: &str, default: bool) -> Result<bool> {
    args.get(key).map_or(Ok(default), |value| {
        value
            .as_bool()
            .ok_or_else(|| anyhow!("Invalid {key}: expected a boolean"))
    })
}

fn count_arg(args: &Value, key: &str, default: usize) -> Result<usize> {
    args.get(key).map_or(Ok(default), |value| {
        value
            .as_u64()
            .and_then(|value| usize::try_from(value).ok())
            .ok_or_else(|| anyhow!("Invalid {key}: expected a nonnegative integer"))
    })
}

fn limit(args: &Value, default: usize) -> usize {
    args["limit"]
        .as_f64()
        .map(|value| value as usize)
        .unwrap_or(default)
}

pub(crate) fn with_root(value: Value, root: &RootSelection) -> Value {
    let mut result = match value {
        Value::Object(_) => value,
        Value::Array(_) => json!({"items": value}),
        _ => json!({"value": value}),
    };
    if result.get("root").is_none() {
        result["root"] = json!(paths::display(&root.path));
    }
    if result.get("rootFallback").is_none() {
        result["rootFallback"] = json!(root.fallback);
    }
    result
}

fn rooted_call(
    roots: &McpRoots,
    selection: &RootSelection,
    name: &str,
    args: &Value,
    cancel: Option<&AtomicBool>,
) -> Value {
    let mut meta = json!({
        "root": paths::display(&selection.path),
        "rootFallback": selection.fallback,
    });
    let mut result = match call(roots, selection, name, args, cancel) {
        Ok(mut result) => {
            if let Some(value) = result["content"][0]["text"]
                .as_str()
                .and_then(|s| serde_json::from_str(s).ok())
            {
                let value = with_root(value, selection);
                meta["root"] = value["root"].clone();
                meta["rootFallback"] = value["rootFallback"].clone();
                result["content"][0]["text"] = json!(value.to_string());
            }
            result
        }
        Err(err) => text(err.to_string(), true),
    };
    result["_meta"] = meta;
    result
}

fn call(
    roots: &McpRoots,
    selected: &RootSelection,
    name: &str,
    args: &Value,
    cancel: Option<&AtomicBool>,
) -> Result<Value> {
    validate_arguments(name, args)?;
    let root = &selected.path;
    let repo_refs = repo_selectors(args)?;
    let restricted = roots.memory_scope != "all";
    if name.starts_with("keel_mem_") && restricted {
        anyhow::ensure!(
            !selected.fallback,
            "Memory access requires a selected repository"
        );
        let boundary = if roots.locked_root().is_some() {
            "locked root memory policy"
        } else {
            "memory policy"
        };
        anyhow::ensure!(
            repo_refs.is_empty(),
            "The {boundary} does not allow ad hoc repositories"
        );
        let requested = args["scope"].as_str().unwrap_or(&roots.memory_scope);
        anyhow::ensure!(
            requested == "project" || (requested == "linked" && roots.memory_scope == "linked"),
            "Memory scope exceeds the {boundary}: {}",
            roots.memory_scope
        );
    }
    let advertised = roots.workspace_refs(root);
    let options = |include_linked| linked::Options {
        explicit: &repo_refs,
        include_linked,
        advertised: if include_linked && !(restricted && name.starts_with("keel_mem_")) {
            &advertised
        } else {
            &[]
        },
        locked_root: roots.locked_root(),
    };
    let scope = || match args.get("scope") {
        None => Ok(roots.memory_scope.as_str()),
        Some(value) if value == "all" => Ok("all"),
        Some(value) if value == "project" => Ok("project"),
        Some(value) if value == "linked" => Ok("linked"),
        _ => Err(anyhow!("Invalid scope: expected project, linked or all")),
    };
    let memory_scope = || -> Result<mem::MemoryScope<'_>> {
        Ok(mem::MemoryScope {
            restricted,
            include_worktrees: bool_arg(args, "includeWorktrees", true)?,
            locked_root: roots.locked_root(),
        })
    };
    let positive = |name: &str, default| {
        args[name]
            .as_f64()
            .filter(|n| n.fract() == 0.0 && (1.0..=9_007_199_254_740_991.0).contains(n))
            .map_or(default, |n| n as usize)
    };
    match name {
        "keel_code_search" => payload(context_client::search_cancellable(root, options(args["includeLinked"] == true), context_client::Search {
            query: required(args, "query")?, scope: "code", limit: count_arg(args, "limit", 8)?,
            max_chars: args.get("maxChars").map(|_| count_arg(args, "maxChars", 12000)).transpose()?,
            paths: &strings(args, "paths").into_iter().map(str::to_owned).collect::<Vec<_>>(),
            lexical: args["lexical"] == true, deep: bool_arg(args, "deep", false)?, catch_up: !bool_arg(args, "noSync", false)?,
        }, cancel)?, false),
        "keel_code_status" => payload(context_client::status_cancellable(root, cancel)?, false),
        "keel_rules_list" => payload(rules::list(root)?, false),
        "keel_rules_match" => {
            let values = strings(args, "paths")
                .into_iter()
                .map(str::to_owned)
                .collect::<Vec<_>>();
            payload(
                rules::match_across_with(
                    selected,
                    &values,
                    (args["git"] == true).then_some(git::Changes::Working),
                    rules::MatchOptions {
                        include_global: args["includeGlobal"] != false,
                        include_body: bool_arg(args, "includeBody", false)?,
                        pinned: args["root"]
                            .as_str()
                            .is_some_and(|value| !trim(value).is_empty())
                            || roots.has_startup_root(),
                        linked: options(args["includeLinked"] == true),
                        ..Default::default()
                    },
                )?,
                false,
            )
        }
        "keel_rules_show" => payload(rules::show(root, required(args, "id")?)?, false),
        "keel_context" => payload(
            context::collect(
                selected,
                context::Options {
                    changes: bool_arg(args, "git", true)?.then_some(git::Changes::Working),
                    task: optional_string(args, "task")?,
                    paths: &strings(args, "paths")
                        .into_iter()
                        .map(str::to_owned)
                        .collect::<Vec<_>>(),
                    memory_policy: &roots.memory_scope,
                    linked: options(bool_arg(args, "includeLinked", false)?),
                    include_body: bool_arg(args, "includeBody", true)?,
                    sessions: count_arg(args, "sessionLimit", 5)?,
                    hotspots: count_arg(args, "hotspotLimit", 5)?,
                },
            )?,
            false,
        ),
        "keel_rules_check" => {
            let report = rules::check(root, args["stale"] == true)?;
            payload(&report, !report.valid)
        }
        "keel_task_list" => {
            let status = args["status"]
                .as_str()
                .filter(|status| matches!(*status, "open" | "done"));
            payload(
                tasks::list_selected(
                    root,
                    status,
                    args["includeArchived"] == true,
                    options(args["includeLinked"] == true),
                )?,
                false,
            )
        }
        "keel_task_create" => {
            let selection = if repo_refs.is_empty() {
                Vec::new()
            } else {
                repos::resolve(root, &repo_refs, false, roots.locked_root())?
                    .targets
                    .into_iter()
                    .skip(1)
                    .map(|repo| repo.selection)
                    .collect()
            };
            payload(
                tasks::create_linked(
                    root,
                    required(args, "title")?,
                    args["slug"].as_str(),
                    selection,
                )?,
                false,
            )
        }
        "keel_task_show" => payload(
            tasks::show_selected(
                root,
                required(args, "id")?,
                options(args["includeLinked"] == true),
            )?,
            false,
        ),
        "keel_verify" => {
            let jobs = args
                .get("jobs")
                .cloned()
                .map(serde_json::from_value::<Jobs>)
                .transpose()?;
            let (report, success) = verify::check(
                root,
                options(args["linked"] == true),
                crate::plan::Request {
                    names: &strings(args, "gates"),
                    mode: verify_mode(args)?,
                    output_mode: args
                        .get("outputMode")
                        .cloned()
                        .map(serde_json::from_value)
                        .transpose()?,
                    jobs,
                    fail_fast: args["failFast"] == true,
                    preview: args["plan"] == true,
                    record: args["record"] == true,
                    task: optional_string(args, "task")?,
                },
                cancel,
            )?;
            payload(report, !success)
        }
        "keel_mem_search" => {
            let scope = scope()?;
            let exclude_session = args["excludeSession"].as_str();
            let filters = mem::SearchOptions {
                current: args["intent"] == "current",
                source: args["source"].as_str(),
                limit: limit(args, 15),
                project_only: scope == "project",
                exclude_sessions: exclude_session.as_slice(),
                include_active: args["includeActive"] == true,
                since: optional_string(args, "since")?,
                role: optional_string(args, "role")?,
                per_session: args.get("perSession").map_or(Ok(1), |value| {
                    value
                        .as_u64()
                        .and_then(|v| usize::try_from(v).ok())
                        .filter(|n| *n > 0)
                        .ok_or_else(|| anyhow!("Invalid perSession: expected a positive integer"))
                })?,
            };
            let query = required(args, "query")?;
            let options = options(scope == "linked" || !repo_refs.is_empty());
            if args["semantic"] == true {
                match context_client::search_cancellable(root, options, context_client::Search {
                    query, scope: "mem", limit: limit(args, 15), max_chars: None, paths: &[], lexical: false, deep: false, catch_up: !bool_arg(args, "noSync", false)?,
                }, cancel) {
                    Ok(result) => return payload(result, false),
                    Err(error) => {
                        context_client::check_cancel(cancel)?;
                        let selection = options.resolve(root)?;
                        let targets = if options.requested() { selection.targets.iter().map(|target| target.root.clone()).collect::<Vec<_>>() } else { Vec::new() };
                        let rows = mem::search_with_scope(root, &targets, query, filters, memory_scope()?)?;
                        return payload(json!({"mode":"local", "degradedReason":error.to_string(), "items":rows}), false);
                    }
                }
            }
            if options.requested() {
                let targets = options.resolve(root)?;
                let roots = targets
                    .targets
                    .iter()
                    .map(|repo| repo.root.clone())
                    .collect::<Vec<_>>();
                let rows = mem::search_with_scope(root, &roots, query, filters, memory_scope()?)?;
                payload(linked::items(rows, &targets), false)
            } else {
                payload(
                    mem::search_with_scope(root, &[], query, filters, memory_scope()?)?,
                    false,
                )
            }
        }
        "keel_mem_sessions" => {
            let scope = scope()?;
            let source = args["source"].as_str();
            let limit = limit(args, 20);
            let options = options(scope == "linked" || !repo_refs.is_empty());
            if options.requested() {
                let targets = options.resolve(root)?;
                let roots = targets
                    .targets
                    .iter()
                    .map(|repo| repo.root.clone())
                    .collect::<Vec<_>>();
                let rows =
                    mem::sessions_with_scope(root, &roots, source, limit, true, memory_scope()?)?;
                payload(linked::items(rows, &targets), false)
            } else {
                payload(
                    mem::sessions_with_scope(
                        root,
                        &[],
                        source,
                        limit,
                        scope == "project",
                        memory_scope()?,
                    )?,
                    false,
                )
            }
        }
        "keel_mem_show" => {
            let scope = scope()?;
            let projects = match scope {
                "linked" => Some(
                    options(true)
                        .resolve(root)?
                        .targets
                        .into_iter()
                        .map(|r| r.root)
                        .collect::<Vec<_>>(),
                ),
                "project" => Some(Vec::new()),
                _ => None,
            };
            let number = |key| args.get(key).map(|_| count_arg(args, key, 0)).transpose();
            anyhow::ensure!(
                args.get("limit").is_none() || args.get("around").is_none(),
                "limit conflicts with around"
            );
            let window = mem::Window::new(
                count_arg(args, "limit", 30)?,
                number("around")?,
                number("before")?,
                number("after")?,
            )?;
            payload(
                mem::show(
                    root,
                    required(args, "sessionId")?,
                    window,
                    projects.as_deref(),
                    memory_scope()?,
                )?,
                false,
            )
        }
        "keel_rules_add" => {
            let id = required(args, "id")?;
            let summary = required(args, "summary")?;
            if args.get("severity").is_some_and(|value| {
                !matches!(value.as_str(), Some("invariant" | "guideline" | "adr"))
            }) {
                bail!("Invalid severity: expected invariant, guideline or adr")
            }
            payload(
                rules::add(
                    root,
                    id,
                    summary,
                    args["severity"].as_str(),
                    &strings(args, "paths"),
                    args["body"].as_str(),
                    args["force"] == true,
                )?,
                false,
            )
        }
        "keel_task_update" => {
            let id = required(args, "id")?;
            let action = required(args, "action")?;
            if matches!(action, "link" | "unlink") {
                payload(
                    tasks::update_repos(root, id, action, &repo_refs, roots.locked_root())?,
                    false,
                )
            } else {
                payload(tasks::update(root, id, action)?, false)
            }
        }
        "keel_hotspots" => payload(
            git::hotspots(root, positive("commits", 100), positive("limit", 10)),
            false,
        ),
        _ => bail!("Unknown tool: {name}"),
    }
}

fn error(id: &Value, code: i32, message: &str) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}})
}

pub(crate) fn desktop_probe(mut roots: McpRoots) -> Result<Value> {
    let mut call = |id: u32, method: &str| {
        let request = json!({"jsonrpc":"2.0","id":id,"method":method,"params":{}});
        handle_request(&mut roots, &request, None, None, &mut None)
            .ok_or_else(|| anyhow!("Missing local MCP response"))
    };
    let init = call(1, "initialize")?;
    let catalog = call(2, "tools/list")?;
    let tools = catalog["result"]["tools"]
        .as_array()
        .ok_or_else(|| anyhow!("Invalid tool list"))?;
    let has = |name: &str| tools.iter().any(|tool| tool["name"] == name);
    Ok(json!({
        "kind":"in-process-stdio-check","version":init["result"]["serverInfo"]["version"],
        "keelTools":tools.len(),"context":has("keel_context"),"codeSearch":has("keel_code_search"),
        "codeStatus":has("keel_code_status"),"projectLocked":roots.locked_root().is_some()
    }))
}

fn handle_request(
    roots: &mut McpRoots,
    request: &Value,
    cancel: Option<&AtomicBool>,
    watch_roots: Option<&mpsc::Sender<std::path::PathBuf>>,
    credit: &mut Option<crate::compact_store::Credit>,
) -> Option<Value> {
    let id = &request["id"];
    let Some(method) = request["method"].as_str() else {
        return Some(error(&Value::Null, -32600, "Invalid Request"));
    };
    if method.starts_with("notifications/") {
        return None;
    }
    if request
        .get("jsonrpc")
        .is_some_and(|version| version.as_str() != Some("2.0"))
    {
        return Some(error(&Value::Null, -32600, "Invalid Request"));
    }
    if !(id.is_null() || id.is_number() || id.is_string()) {
        return Some(error(&Value::Null, -32600, "Invalid Request"));
    }
    let result = match method {
        "initialize" => {
            roots.initialize(&request["params"]);
            let mut init = json!({"protocolVersion": PROTOCOL_VERSION, "capabilities": {"tools": {}},
                "serverInfo": {"name": env!("CARGO_PKG_NAME"), "version": env!("CARGO_PKG_VERSION")}});
            if roots.desktop {
                init["instructions"] = json!(crate::desktop::INSTRUCTIONS);
            }
            init
        }
        "ping" => json!({}),
        "tools/list" => {
            let mut catalog = tools(&roots.memory_scope);
            output::advertise(roots, &mut catalog);
            if roots.desktop && let Some(entries) = catalog["tools"].as_array_mut() {
                for entry in entries {
                    entry["inputSchema"]["properties"]["root"]["description"] = json!(crate::desktop::ROOT_HINT);
                }
            }
            catalog
        }
        "tools/call" => {
            let params = &request["params"];
            let Some(name) = params["name"].as_str().filter(|name| !name.is_empty()) else {
                return Some(error(id, -32602, "Missing tool name"));
            };
            let empty = json!({});
            let args = params.get("arguments").unwrap_or(&empty);
            if name.starts_with("keel_output_") {
                if id.is_null() {
                    return None;
                }
                output::call(roots, name, args, credit)
            } else if args.get("root").is_some_and(|raw| !raw.is_string()) {
                let mut result = text(format!("Invalid root directory: {}", args["root"]), true);
                result["_meta"] = json!({"root": null});
                result
            } else {
                let match_paths = if name == "keel_rules_match" {
                    strings(args, "paths")
                } else {
                    Vec::new()
                };
                let resolve_call = || -> Result<(RootSelection, Option<Value>)> {
                    if args.get("root").is_none()
                        && !(roots.memory_scope != "all" && name.starts_with("keel_mem_"))
                        && matches!(
                            name,
                            "keel_rules_match"
                                | "keel_task_list"
                                | "keel_task_show"
                                | "keel_verify"
                                | "keel_mem_search"
                                | "keel_mem_sessions"
                                | "keel_code_search"
                                | "keel_context"
                        )
                        && args.get("task").is_none()
                        && let Some((root, rebased)) =
                            roots.unrooted_repos(&repo_selectors(args)?)?
                    {
                        let mut args = args.clone();
                        args["repos"] = json!(rebased);
                        return Ok((
                            RootSelection {
                                path: root,
                                fallback: false,
                            },
                            Some(args),
                        ));
                    }
                    let raw = args["root"].as_str();
                    let select_many = args["linked"] == true
                        || args["repos"]
                            .as_array()
                            .is_some_and(|repos| !repos.is_empty());
                    let selected = if name == "keel_verify" && select_many && args["record"] != true
                    {
                        roots.for_linked_call(name, raw, &match_paths, true)?
                    } else {
                        roots.for_call(name, raw, &match_paths)?
                    };
                    Ok((selected, None))
                };
                match resolve_call() {
                    Ok((selection, rebased)) => {
                        if !roots.desktop && !selection.fallback && args["noSync"] != true && validate_arguments(name, args).is_ok()
                            && let Some(watch_roots) = watch_roots {
                            let _ = watch_roots.send(selection.path.clone());
                        }
                        rooted_call(
                        roots,
                        &selection,
                        name,
                        rebased.as_ref().unwrap_or(args),
                        cancel,
                    )},
                    Err(err) => {
                        let mut result = text(err.to_string(), true);
                        result["_meta"] = json!({"root": null});
                        result
                    }
                }
            }
        }
        _ => return Some(error(id, -32601, &format!("Method not found: {method}"))),
    };
    Some(json!({"jsonrpc": "2.0", "id": id, "result": result}))
}

type CancelFlags = Arc<Mutex<HashMap<String, Arc<AtomicBool>>>>;

struct Frame {
    value: Value,
    cancellation: Option<(String, Arc<AtomicBool>)>,
}

fn remote_call(value: &Value) -> bool {
    value["method"] == "tools/call" && (matches!(value["params"]["name"].as_str(), Some("keel_code_search" | "keel_code_status"))
        || (value["params"]["name"] == "keel_mem_search" && value["params"]["arguments"]["semantic"] == true))
}

fn feed(
    mut input: impl BufRead,
    tx: mpsc::Sender<io::Result<Option<Frame>>>,
    flags: CancelFlags,
) {
    let mut line = Vec::new();
    loop {
        line.clear();
        match input.read_until(b'\n', &mut line) {
            Ok(0) => return,
            Err(err) => {
                let _ = tx.send(Err(err));
                return;
            }
            Ok(_) => {}
        }
        let raw = std::str::from_utf8(&line).ok().map(trim);
        if raw == Some("") {
            continue;
        }
        let Some(value) = raw.and_then(|s| serde_json::from_str::<Value>(s).ok()) else {
            if tx.send(Ok(None)).is_err() {
                return;
            }
            continue;
        };
        if value["method"] == "notifications/cancelled" {
            let id = &value["params"]["requestId"];
            if !id.is_null()
                && let Some(flag) = flags
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .get(&id.to_string())
            {
                flag.store(true, Ordering::Relaxed);
            }
            continue;
        }
        let cancellation = (value["method"] == "tools/call"
            && (value["params"]["name"] == "keel_verify"
                || value["params"]["name"]
                    .as_str()
                    .is_some_and(|name| name.starts_with("keel_output_"))
                || remote_call(&value))
            && (value["id"].is_number() || value["id"].is_string()))
        .then(|| {
            let id = value["id"].to_string();
            let flag = Arc::new(AtomicBool::new(false));
            flags
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(id.clone(), flag.clone());
            (id, flag)
        });
        if tx
            .send(Ok(Some(Frame {
                value,
                cancellation,
            })))
            .is_err()
        {
            return;
        }
    }
}

fn write_frame(output: &mut impl Write, frame: &Value) -> io::Result<()> {
    serde_json::to_writer(&mut *output, frame)?;
    output.write_all(b"\n")?;
    output.flush()
}

struct ActiveVerification {
    job: Option<std::thread::JoinHandle<Option<Value>>>,
    cancellation: Option<(String, Arc<AtomicBool>)>,
}

const MAX_REMOTE_JOBS: usize = 4;

#[derive(Default)]
struct RemoteJobs {
    active: Vec<ActiveVerification>,
    queued: std::collections::VecDeque<(Frame, McpRoots)>,
}

impl RemoteJobs {
    fn stop(&self) {
        for work in &self.active {
            if let Some((_, flag)) = &work.cancellation { flag.store(true, Ordering::Relaxed); }
        }
        for (frame, _) in &self.queued {
            if let Some((_, flag)) = &frame.cancellation { flag.store(true, Ordering::Relaxed); }
        }
    }

    fn poll(&mut self, flags: &CancelFlags, output: &mut impl Write, watch_roots: &mpsc::Sender<std::path::PathBuf>, eof: bool) -> io::Result<()> {
        let mut index = 0;
        while index < self.active.len() {
            if !self.active[index].job.as_ref().unwrap().is_finished() { index += 1; continue; }
            let mut work = self.active.swap_remove(index);
            let response = work.job.take().unwrap().join().map_err(|_| io::Error::other("Remote context worker failed"))?;
            let cancelled = work.cancellation.as_ref().is_some_and(|(_, flag)| flag.load(Ordering::Relaxed));
            forget_request(flags, work.cancellation.take());
            if !cancelled && !eof && let Some(response) = response { write_frame(output, &response)?; }
        }
        while self.active.len() < MAX_REMOTE_JOBS {
            let Some((frame, mut roots)) = self.queued.pop_front() else { break };
            if eof || frame.cancellation.as_ref().is_some_and(|(_, flag)| flag.load(Ordering::Relaxed)) {
                forget_request(flags, frame.cancellation);
                continue;
            }
            let Frame { value, cancellation } = frame;
            let cancel = cancellation.as_ref().map(|(_, flag)| flag.clone());
            let touched = watch_roots.clone();
            let job = std::thread::Builder::new()
                .name("keel-remote-context".into())
                .spawn(move || {
                    if context_client::check_cancel(cancel.as_deref()).is_err() {
                        return None;
                    }
                    handle_request(
                        &mut roots,
                        &value,
                        cancel.as_deref(),
                        Some(&touched),
                        &mut None,
                    )
                })?;
            self.active.push(ActiveVerification { job: Some(job), cancellation });
        }
        Ok(())
    }
}

impl Drop for RemoteJobs {
    fn drop(&mut self) { self.stop(); }
}

impl Drop for ActiveVerification {
    fn drop(&mut self) {
        if let Some(job) = self.job.take() {
            if let Some((_, cancel)) = &self.cancellation {
                cancel.store(true, Ordering::Release);
            }
            let _ = job.join();
        }
    }
}

fn forget_request(flags: &CancelFlags, request: Option<(String, Arc<AtomicBool>)>) {
    if let Some((id, flag)) = request {
        let mut locked = flags.lock().unwrap_or_else(|e| e.into_inner());
        if locked
            .get(&id)
            .is_some_and(|current| Arc::ptr_eq(current, &flag))
        {
            locked.remove(&id);
        }
    }
}

pub fn serve_session(
    mut roots: McpRoots,
    input: impl BufRead + Send + 'static,
    mut output: impl Write,
) -> io::Result<()> {
    let mut watchers = context_client::WatchPool::default();
    let watch_startup = !roots.desktop && !output::enabled();
    let mut watched_root = None;
    let (watch_tx, watch_rx) = mpsc::channel::<std::path::PathBuf>();
    let mut remote = RemoteJobs::default();
    // The reader must keep reaching cancellation notifications while a tool
    // runs; backpressure here would block cancellation behind queued requests.
    let (tx, rx) = mpsc::channel();
    let flags: CancelFlags = Arc::new(Mutex::new(HashMap::new()));
    let reader_flags = flags.clone();
    std::thread::Builder::new()
        .name("keel-mcp-reader".into())
        .spawn(move || feed(input, tx, reader_flags))?;
    let mut roots_query = None;
    let mut roots_generation = 0_u64;
    let mut refresh_pending = false;
    let mut active: Option<ActiveVerification> = None;
    let mut queued = std::collections::VecDeque::new();
    let mut eof = false;
    loop {
        verify::check_interrupted()?;
        watchers.reap();
        for root in watch_rx.try_iter() { if !eof { watchers.touch(&root, roots.locked_root()); } }
        remote.poll(&flags, &mut output, &watch_tx, eof)?;
        if !eof
            && watch_startup
            && let Ok(selected) = roots.for_call("keel_code_status", None, &[])
            && !selected.fallback
            && watched_root.as_ref() != Some(&selected.path)
        {
            watched_root = Some(selected.path.clone());
            watchers.touch(&selected.path, roots.locked_root());
        }
        if active
            .as_ref()
            .is_some_and(|work| eof || work.job.as_ref().unwrap().is_finished())
        {
            let mut work = active.take().unwrap();
            let response = work
                .job
                .take()
                .unwrap()
                .join()
                .map_err(|_| io::Error::other("Verification worker failed"))?;
            forget_request(&flags, work.cancellation.take());
            verify::check_interrupted()?;
            if let Some(response) = response {
                write_frame(&mut output, &response)?;
            }
        }
        let pending = if active.is_none() {
            queued.pop_front()
        } else {
            None
        };
        let (frame, snapshot) = if let Some((frame, snapshot)) = pending {
            (frame, Some(snapshot))
        } else if eof {
            break;
        } else {
            match rx.recv_timeout(std::time::Duration::from_millis(10)) {
                Ok(Ok(Some(frame))) => (frame, None),
                Ok(Ok(None)) => {
                    write_frame(&mut output, &error(&Value::Null, -32700, "Parse error"))?;
                    continue;
                }
                Ok(Err(err)) => return Err(err),
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    eof = true;
                    remote.stop();
                    watchers.stop();
                    continue;
                }
            }
        };
        verify::check_interrupted()?;
        let tool = (frame.value["method"] == "tools/call")
            .then(|| frame.value["params"]["name"].as_str())
            .flatten();
        if remote_call(&frame.value) {
            remote.queued.push_back((frame, snapshot.unwrap_or_else(|| roots.clone())));
            continue;
        }
        if active.is_some()
            && matches!(
                tool,
                Some("keel_verify" | "keel_rules_add" | "keel_task_create" | "keel_task_update")
            )
        {
            queued.push_back((frame, roots.clone()));
            continue;
        }
        if tool == Some("keel_verify") {
            let mut snapshot = snapshot.unwrap_or_else(|| roots.clone());
            let Frame {
                value,
                cancellation,
            } = frame;
            let cancel = cancellation.as_ref().map(|(_, flag)| flag.clone());
            let touched = watch_tx.clone();
            let job = std::thread::Builder::new()
                .name("keel-verify".into())
                .spawn(move || {
                    handle_request(
                        &mut snapshot,
                        &value,
                        cancel.as_deref(),
                        Some(&touched),
                        &mut None,
                    )
                })?;
            active = Some(ActiveVerification {
                job: Some(job),
                cancellation,
            });
            continue;
        }
        let Frame {
            value,
            cancellation,
        } = frame;
        let mut snapshot = snapshot;
        let mut credit = None;
        let cancelled = || {
            cancellation
                .as_ref()
                .is_some_and(|(_, flag)| flag.load(Ordering::Acquire))
        };
        let method = value["method"].as_str();
        if method == Some("initialize") {
            roots_query = None;
            refresh_pending = false;
        }
        if matches!(
            method,
            Some("notifications/initialized" | "notifications/roots/list_changed")
        ) && roots.supports_roots()
        {
            refresh_pending = true;
        }
        if method.is_none() && (value.get("result").is_some() || value.get("error").is_some()) {
            if roots_query.as_ref() == Some(&value["id"]) {
                roots_query = None;
                roots.replace_roots(&value["result"]["roots"]);
            }
        } else if !cancelled()
            && let Some(response) = handle_request(
                snapshot.as_mut().unwrap_or(&mut roots),
                &value,
                cancellation.as_ref().map(|(_, flag)| flag.as_ref()),
                Some(&watch_tx),
                &mut credit,
            )
            && !cancelled()
        {
            verify::check_interrupted()?;
            write_frame(&mut output, &response)?;
            verify::check_interrupted()?;
            if let Some(credit) = credit
                && !cancelled()
                && credit.commit(false).is_err()
            {
                let _ = writeln!(
                    io::stderr(),
                    "Compact output delivered, but recovery accounting could not be confirmed"
                );
            }
        }
        forget_request(&flags, cancellation);
        verify::check_interrupted()?;
        if refresh_pending && roots_query.is_none() {
            refresh_pending = false;
            roots_generation += 1;
            let id = json!(format!("keel/roots/{roots_generation}"));
            write_frame(
                &mut output,
                &json!({"jsonrpc":"2.0", "id":id, "method":"roots/list", "params":{}}),
            )?;
            roots_query = Some(id);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn malformed_frames_do_not_interrupt_following_requests() {
        let input = b" \r\n\xff\nnull\n[]\n{}\n{\"method\":\"notifications/test\"}\n{\"id\":\"ok\",\"method\":\"ping\"}";
        let mut output = Vec::new();
        let roots = McpRoots::new(Path::new("."), None, false).unwrap();
        serve_session(roots, &input[..], &mut output).unwrap();
        let output = String::from_utf8(output).unwrap();
        let frames: Vec<Value> = output
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(frames.len(), 5);
        assert_eq!(frames[0], error(&Value::Null, -32700, "Parse error"));
        assert!(
            frames[1..4]
                .iter()
                .all(|frame| frame["error"]["code"] == -32600)
        );
        assert_eq!(frames[4], json!({"jsonrpc":"2.0", "id":"ok", "result":{}}));
    }
}
