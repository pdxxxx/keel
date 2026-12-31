use super::{McpRoots, text, tool};
use crate::{
    compact_store::{Credit, OutputProject},
    paths,
};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{env, path::Path, sync::LazyLock};

const INVALID: &str = "Compact output unavailable or invalid request";
const MAX_ITEMS: usize = 50;
const MAX_TEXT: usize = 16_000;

pub(super) fn enabled() -> bool {
    env::var("KEEL_COMPACT_MCP_OUTPUT").as_deref() == Ok("1")
}

fn project(roots: &McpRoots, requested: Option<&str>) -> Result<OutputProject> {
    ensure!(
        enabled() && !roots.desktop && roots.has_startup_root(),
        INVALID
    );
    let locked = roots.locked_root().context(INVALID)?;
    #[cfg(windows)]
    ensure!(
        matches!(locked.components().next(), Some(std::path::Component::Prefix(prefix)) if matches!(prefix.kind(), std::path::Prefix::Disk(_))),
        INVALID
    );
    if let Some(raw) = requested {
        ensure!(Path::new(raw) == locked, INVALID);
    }
    let selected = roots.for_call("keel_output_list", None, &[])?;
    ensure!(!selected.fallback && selected.path == locked, INVALID);
    OutputProject::open(locked)
}

static TOOLS: LazyLock<[Value; 3]> = LazyLock::new(|| {
    let id = json!({"type":"string", "pattern":"^[0-9a-f]{32}$", "maxLength":32});
    let lines = json!({"type":"string", "pattern":"^[0-9]+:[0-9]+$", "maxLength":41, "description":"Inclusive 1-based A:B"});
    let mut tools = [
        tool(
            "keel_output_list",
            "List recent retained local output metadata only.",
            json!({
                "limit":{"type":"integer", "minimum":1, "maximum":MAX_ITEMS, "default":20}
            }),
            &[],
        ),
        tool(
            "keel_output_show",
            "Read a local output preview or inclusive line range. May contain secrets.",
            json!({
                "id":id, "lines":lines
            }),
            &["id"],
        ),
        tool(
            "keel_output_expand",
            "Read bounded original records for one selector. May contain secrets.",
            json!({
                "id":id, "lines":lines,
                "file":{"type":"string", "minLength":1, "maxLength":4096, "description":"Exact repository-relative path, up to 4096 bytes"},
                "match":{"type":"string", "minLength":1, "maxLength":4096, "description":"Case-sensitive literal, up to 4096 bytes"},
                "errors":{"type":"boolean", "const":true}
            }),
            &["id"],
        ),
    ];
    tools[2]["inputSchema"]["oneOf"] = json!([
        {"required":["file"]}, {"required":["match"]}, {"required":["errors"]}, {"required":["lines"]}
    ]);
    for entry in &mut tools {
        entry["inputSchema"]["properties"]["root"] = json!({
            "type":"string", "minLength":1, "maxLength":4096, "description":"Omit or supply the exact locked repository root"
        });
    }
    tools
});

pub(super) fn advertise(roots: &McpRoots, catalog: &mut Value) {
    if project(roots, None).is_ok_and(|project| project.available()) {
        catalog["tools"]
            .as_array_mut()
            .unwrap()
            .extend(TOOLS.iter().cloned());
    }
}

fn read(roots: &McpRoots, name: &str, args: &Value) -> Result<(Value, Option<Credit>)> {
    let entry = TOOLS
        .iter()
        .find(|entry| entry["name"] == name)
        .context(INVALID)?;
    let properties = &entry["inputSchema"]["properties"];
    for (key, value) in args.as_object().context(INVALID)? {
        let field = &properties[key];
        let valid = match field["type"].as_str() {
            Some("string") => value.as_str().is_some_and(|raw| {
                !raw.is_empty() && raw.len() as u64 <= field["maxLength"].as_u64().unwrap()
            }),
            Some("integer") => value
                .as_u64()
                .is_some_and(|limit| (1..=MAX_ITEMS as u64).contains(&limit)),
            Some("boolean") => value == true,
            _ => false,
        };
        ensure!(valid, INVALID);
    }
    let project = project(roots, args["root"].as_str())?;
    if name == "keel_output_list" {
        let limit = super::count_arg(args, "limit", 20)?;
        let mut items = project.list(limit + 1)?;
        let clipped = items.len() > limit;
        items.truncate(limit);
        return Ok((json!({"items":items, "clipped":clipped}), None));
    }
    let id = args["id"].as_str().context(INVALID)?;
    let lines = args["lines"].as_str();
    let recovery = if name == "keel_output_show" || lines.is_some() {
        ensure!(
            args.get("file").is_none()
                && args.get("match").is_none()
                && args.get("errors").is_none(),
            INVALID
        );
        project.show(id, lines)?
    } else {
        project.select(
            id,
            args["file"].as_str(),
            args["match"].as_str(),
            args["errors"] == true,
        )?
    };
    recovery.bounded(MAX_TEXT - 128)
}

pub(super) fn call(
    roots: &McpRoots,
    name: &str,
    args: &Value,
    credit: &mut Option<Credit>,
) -> Value {
    let Ok((value, pending)) = read(roots, name, args) else {
        return text(INVALID.to_owned(), true);
    };
    let message = value.to_string();
    if message.chars().count() > MAX_TEXT {
        return text(INVALID.to_owned(), true);
    }
    *credit = pending;
    let mut result = text(message, false);
    result["_meta"] =
        json!({"root":paths::display(roots.locked_root().unwrap()), "rootFallback":false});
    result
}
