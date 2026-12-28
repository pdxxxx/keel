use crate::{
    compact_store,
    context_client::settings,
    hook::{self, Host, Mode, Target},
    paths,
};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{env, fs, io::Read, path::Path, time::Duration};

const LIMIT: u64 = 4 * 1024 * 1024;

pub(crate) fn read(path: &Path) -> Result<Option<String>> {
    settings::no_links(path)?;
    if !path.try_exists()? {
        return Ok(None);
    }
    ensure!(path.is_file(), "Expected settings file");
    let mut text = String::new();
    fs::File::open(path)?
        .take(LIMIT + 1)
        .read_to_string(&mut text)?;
    ensure!(text.len() as u64 <= LIMIT, "Oversized settings");
    Ok(Some(text))
}

pub(crate) fn json_settings(path: &Path) -> Result<Value> {
    let Some(text) = read(path)? else {
        return Ok(json!({}));
    };
    let value = hook::strict::decode(text.as_bytes())?;
    ensure!(value.is_object(), "Invalid settings");
    Ok(value)
}

fn trust(
    config: &toml::Table,
    hooks: &Value,
    file: &Path,
    event: &str,
    command: &str,
) -> &'static str {
    if config
        .get("features")
        .and_then(|flags| flags.get("hooks"))
        .and_then(toml::Value::as_bool)
        == Some(false)
    {
        return "disabled";
    }
    let name = if event == "PreToolUse" {
        "pre_tool_use"
    } else {
        "user_prompt_submit"
    };
    let states = config
        .get("hooks")
        .and_then(|hooks| hooks.get("state"))
        .and_then(toml::Value::as_table);
    for (group, record) in hooks["hooks"][event]
        .as_array()
        .into_iter()
        .flatten()
        .enumerate()
    {
        for (index, handler) in record["hooks"].as_array().into_iter().flatten().enumerate() {
            if handler["command"] != command {
                continue;
            }
            let suffix = format!(":{name}:{group}:{index}");
            let state = states.and_then(|table| {
                table
                    .get(&format!("{}{suffix}", file.display()))
                    .or_else(|| table.get(&format!("{}{suffix}", paths::display(file))))
            });
            if state
                .and_then(|item| item.get("enabled"))
                .and_then(toml::Value::as_bool)
                == Some(false)
            {
                return "disabled";
            }
            return if state
                .and_then(|item| item.get("trusted_hash"))
                .and_then(toml::Value::as_str)
                .is_some_and(|value| !value.is_empty())
            {
                "recorded"
            } else {
                "not-recorded"
            };
        }
    }
    "not-installed"
}

fn local_route(address: &str, routes: &[&str]) -> bool {
    let Ok(url) = url::Url::parse(address) else {
        return false;
    };
    url.scheme() == "http"
        && url.username().is_empty()
        && url.password().is_none()
        && url.query().is_none()
        && url.fragment().is_none()
        && matches!(url.host(), Some(url::Host::Ipv4(ip)) if ip.is_loopback())
        && routes.contains(&url.path())
}

pub(crate) fn desktop_probe(address: &str) -> Result<Value> {
    ensure!(
        local_route(address, &["/mcp/magpie/hub/claude-desktop"]),
        "Not a local Desktop route"
    );
    probe(address)
}

fn probe(address: &str) -> Result<Value> {
    let client = ureq::AgentBuilder::new()
        .redirects(0)
        .timeout(Duration::from_secs(4))
        .build();
    let request = |body: Value, session: Option<&str>| -> Result<ureq::Response> {
        let mut post = client
            .post(address)
            .set("Content-Type", "application/json")
            .set("Accept", "application/json, text/event-stream");
        if let Some(id) = session {
            post = post
                .set("Mcp-Session-Id", id)
                .set("MCP-Protocol-Version", "2025-06-18");
        }
        let response = post.send_bytes(&serde_json::to_vec(&body)?)?;
        ensure!(
            (200..300).contains(&response.status()),
            "MCP request failed"
        );
        Ok(response)
    };
    let decode = |response: ureq::Response| -> Result<Value> {
        let mut data = Vec::new();
        response
            .into_reader()
            .take(LIMIT + 1)
            .read_to_end(&mut data)?;
        ensure!(data.len() as u64 <= LIMIT, "MCP response too large");
        Ok(serde_json::from_slice(&data)?)
    };
    let init = request(
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{
            "protocolVersion":"2025-06-18","capabilities":{},
            "clientInfo":{"name":"keel-doctor","version":env!("CARGO_PKG_VERSION")}
        }}),
        None,
    )?;
    let session = init
        .header("Mcp-Session-Id")
        .context("No MCP session")?
        .to_owned();
    ensure!(
        decode(init)?["result"]["protocolVersion"] == "2025-06-18",
        "Unexpected MCP protocol"
    );
    let result = (|| -> Result<Value> {
        request(
            json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
            Some(&session),
        )?;
        let response = decode(request(
            json!({"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}}),
            Some(&session),
        )?)?;
        let tools = response["result"]["tools"]
            .as_array()
            .context("Invalid tool list")?;
        let names: Vec<_> = tools
            .iter()
            .filter_map(|tool| tool["name"].as_str()?.strip_prefix("keel__keel_"))
            .collect();
        Ok(
            json!({"reachable":true,"keelTools":names.len(),"context":names.contains(&"context"),
            "codeSearch":names.contains(&"code_search"),"codeStatus":names.contains(&"code_status")}),
        )
    })();
    let _ = client
        .delete(address)
        .set("Mcp-Session-Id", &session)
        .set("MCP-Protocol-Version", "2025-06-18")
        .call();
    result
}

fn mcp(host: Host, address: Option<&str>, direct: bool, live: bool) -> Value {
    let mut report = json!({"direct":direct,"magpie":address.is_some(),"probe":"not-requested"});
    if live {
        let routes: &[&str] = match host {
            Host::Codex => &["/mcp/magpie/hub/codex"],
            Host::Claude => &["/mcp/magpie/hub/claude"],
            Host::Antigravity => &["/mcp/magpie/hub/agy", "/mcp/magpie/hub/antigravity"],
            _ => &[],
        };
        report["probe"] = match address.filter(|url| local_route(url, routes)) {
            Some(url) => probe(url).unwrap_or_else(|_| json!({"reachable":false})),
            None => json!("no-supported-loopback-route"),
        };
    }
    report
}

fn integration(home: &Path, host: Host, live: bool) -> Result<(Value, Value)> {
    if host == Host::Codex {
        let directory = env::var_os("CODEX_HOME").map_or_else(|| home.join(".codex"), Into::into);
        ensure!(directory.is_absolute(), "Invalid Codex home");
        let cfg: toml::Table = read(&directory.join("config.toml"))?
            .unwrap_or_default()
            .parse()?;
        let file = directory.join("hooks.json");
        let hooks = json_settings(&file)?;
        let server = |name: &str| {
            cfg.get("mcp_servers")?
                .get(name)
                .filter(|item| item.get("enabled").and_then(toml::Value::as_bool) != Some(false))
        };
        let address = server("magpie")
            .and_then(|item| item.get("url"))
            .and_then(toml::Value::as_str);
        let trust_state = json!({
            "reminder":trust(&cfg,&hooks,&file,"UserPromptSubmit","keel hook emit --host codex"),
            "compact":trust(&cfg,&hooks,&file,"PreToolUse","keel hook emit --host codex --compact")
        });
        return Ok((
            mcp(host, address, server("keel").is_some(), live),
            trust_state,
        ));
    }
    let path = if host == Host::Claude {
        env::var_os("CLAUDE_CONFIG_DIR").map_or_else(
            || home.join(".claude.json"),
            |dir| Path::new(&dir).join(".claude.json"),
        )
    } else {
        home.join(".gemini/config/mcp_config.json")
    };
    ensure!(path.is_absolute(), "Invalid settings path");
    let data = json_settings(&path)?;
    let server = |name: &str| {
        data["mcpServers"].get(name).filter(|entry| {
            entry.is_object() && entry["disabled"] != true && entry["enabled"] != false
        })
    };
    let address = server("magpie")
        .and_then(|entry| entry.get("url").or_else(|| entry.get("serverUrl")))
        .and_then(Value::as_str);
    Ok((
        mcp(host, address, server("keel").is_some(), live),
        json!("host-managed"),
    ))
}

pub(crate) fn check(root: &paths::RootSelection, live: bool) -> Result<Value> {
    let global = hook::scope(&root.path, false, true, false)?;
    let mut hosts = Vec::new();
    for host in [Host::Codex, Host::Claude, Host::Antigravity] {
        let status = |compact: bool| -> Result<Value> {
            let report = hook::configure(
                &global,
                Target::single(host),
                true,
                Mode::Status,
                false,
                compact.then_some(root.path.as_path()),
            )?;
            let data = serde_json::to_value(report)?;
            let entry = &data["targets"][0];
            let mut status = json!({
                "installed":entry["installed"], "event":entry["event"], "notes":data["notes"]
            });
            if let Some(enabled) = entry.get("powershell") {
                status["powershell"] = enabled.clone();
            }
            Ok(status)
        };
        let (mcp, trust) = integration(&global.path, host, live)
            .unwrap_or_else(|_| (json!("invalid-settings"), json!("unknown")));
        hosts.push(json!({
            "host":host.name(), "mcp":mcp, "trust":trust,
            "reminder":status(false).unwrap_or_else(|_| json!({"error":"settings-unavailable"})),
            "compact":status(true).unwrap_or_else(|_| json!({"error":"settings-unavailable"}))
        }));
    }
    let claude = hosts
        .iter()
        .find(|entry| entry["host"] == "claude")
        .context("Missing Claude host")?;
    hosts.push(crate::desktop::diagnostic(claude, live));
    let enabled = !root.fallback && compact_store::automatic_reporting(&root.path);
    Ok(json!({
        "clientVersion": env!("CARGO_PKG_VERSION"), "executable":env::current_exe()?.display().to_string(),
        "autoSyncEnabled":enabled, "hosts":hosts,
        "scope":"Global registrations. Recorded trust is not proof of current approval. A tool listing is not a host invocation."
    }))
}
