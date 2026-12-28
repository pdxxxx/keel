mod config;

use crate::{context_client, hosts, mcp::McpRoots, paths};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::path::Path;

pub(crate) const INSTRUCTIONS: &str = "Keel is pinned to the host project selected at installation. Start with keel_context. Omit root (or use .) for the selected project, including in local Cowork. Never pass virtual-machine paths. Request repo-relative paths when filtering code. Only run verification or change tasks and rules when requested.";
pub(crate) const ROOT_HINT: &str = "Omit this argument for the selected host project, including in Cowork. Do not pass a VM mount path.";

fn project(repo: &Path) -> Result<std::path::PathBuf> {
    ensure!(repo.is_absolute(), "Expected an absolute host repository");
    #[cfg(windows)]
    ensure!(
        matches!(repo.components().next(), Some(std::path::Component::Prefix(prefix))
            if matches!(prefix.kind(), std::path::Prefix::Disk(_))),
        "Desktop requires a local Windows drive"
    );
    let (root, _) = context_client::workspace(repo)
        .context("Choose the root of an existing Git or Keel project outside HOME")?;
    ensure!(
        root.is_dir() && root.to_str().is_some(),
        "Invalid Desktop project"
    );
    for marker in [".keel/config.yaml", ".git"] {
        let path = root.join(marker);
        paths::check_write(&root, &path)?;
        if path.is_file() || (marker == ".git" && path.is_dir()) {
            return Ok(root);
        }
    }
    anyhow::bail!("Missing Desktop project marker")
}

pub(crate) fn roots(repo: &Path) -> Result<McpRoots> {
    let root = project(repo)?;
    let mut roots = McpRoots::new(&root, Some(&root), true)?;
    roots.desktop = true;
    Ok(roots)
}

pub(crate) fn edit(repo: Option<&Path>, dry_run: bool) -> Result<Value> {
    let selected = repo.map(project).transpose()?;
    config::edit(selected.as_deref(), dry_run)
}

fn probe(inspection: &config::Inspection) -> Result<Value> {
    if let Some(root) = &inspection.direct_root {
        return crate::mcp::desktop_probe(roots(root)?);
    }
    if inspection.plain_stdio {
        let home = paths::home_dir().context("Missing home directory")?;
        return crate::mcp::desktop_probe(McpRoots::new(&home, None, false)?);
    }
    if let Some(address) = &inspection.magpie_url {
        return hosts::desktop_probe(address);
    }
    Ok(json!("no-supported-registration"))
}

pub(crate) fn status(live: bool) -> Result<Value> {
    let inspection = config::inspect()?;
    let result = if live {
        probe(&inspection).unwrap_or_else(|_| json!({"available":false,"reason":"probe-failed"}))
    } else {
        json!("not-requested")
    };
    let mut report = inspection.report;
    report["probe"] = result;
    report["host"] = json!("claude-desktop");
    Ok(report)
}

pub(crate) fn diagnostic(claude: &Value, live: bool) -> Value {
    let mcp = status(live).unwrap_or_else(|_| json!({"error":"settings-unavailable"}));
    json!({
        "host":"claude-desktop",
        "surfaces":{
            "chat":{"mcp":"desktop","shellHooks":false},
            "code":{
                "sharedWith":"claude","scope":"local",
                "reminder":claude["reminder"],"compact":claude["compact"],
                "mcp":claude["mcp"],"alsoReadsDesktopConfig":true
            },
            "cowork":{
                "mcp":"local-desktop-only","cloudUsesLocalMcp":false,
                "shellHooks":false,"rootHint":ROOT_HINT
            }
        },
        "mcp":mcp,
        "scope":"Registrations and optional transport diagnostics only. Not proof of an active Desktop conversation."
    })
}
