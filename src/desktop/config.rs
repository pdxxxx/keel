use crate::{context_client::settings, hook::strict, hosts, paths};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{
    env, fs,
    path::{Component, Path, PathBuf},
};

pub(super) struct Inspection {
    pub(super) report: Value,
    pub(super) direct_root: Option<PathBuf>,
    pub(super) magpie_url: Option<String>,
    pub(super) plain_stdio: bool,
}

struct Config {
    path: PathBuf,
    original: Option<String>,
    data: Value,
    ambiguous: bool,
    bundle: bool,
}

fn user_dir(path: PathBuf) -> Result<PathBuf> {
    ensure!(
        path.is_absolute()
            && path.parent().is_some()
            && path.to_str().is_some()
            && !path.components().any(|part| part == Component::ParentDir),
        "Invalid Claude Desktop user directory"
    );
    settings::no_links(&path)?;
    Ok(path)
}

fn app_dirs() -> Result<Vec<PathBuf>> {
    let directory = |name: &str| {
        env::var_os(name)
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
    };
    let mut dirs = Vec::new();
    if cfg!(windows) {
        if let Some(local) = directory("LOCALAPPDATA") {
            let local = user_dir(local)?;
            let package = local.join("Packages").join("Claude_pzs8sxrjxfjjc");
            settings::no_links(&package)?;
            if package.try_exists()? {
                let cache = package.join("LocalCache");
                dirs.push(cache.join("Local").join("Claude"));
                dirs.push(cache.join("Roaming").join("Claude"));
            }
            let standard = local.join("Claude");
            settings::no_links(&standard)?;
            if standard.try_exists()? {
                dirs.push(standard);
            }
        }
        let roaming = directory("APPDATA").context("Missing APPDATA for Claude Desktop")?;
        dirs.push(user_dir(roaming)?.join("Claude"));
    } else if cfg!(target_os = "macos") {
        let home = user_dir(paths::home_dir().context("Missing HOME for Claude Desktop")?)?;
        dirs.push(home.join("Library/Application Support/Claude"));
    } else if let Some(base) = directory("XDG_CONFIG_HOME") {
        dirs.push(user_dir(base)?.join("Claude"));
    } else {
        let home = user_dir(paths::home_dir().context("Missing HOME for Claude Desktop")?)?;
        dirs.push(home.join(".config/Claude"));
    }
    Ok(dirs)
}

fn has_bundle(app: &Path) -> Result<bool> {
    let extensions = app.join("Claude Extensions");
    settings::no_links(&extensions)?;
    if !extensions.try_exists()? {
        return Ok(false);
    }
    for item in fs::read_dir(extensions)? {
        let item = item?;
        settings::no_links(&item.path())?;
        if item.file_type()?.is_dir() {
            let manifest = hosts::json_settings(&item.path().join("manifest.json"))?;
            if manifest["name"] == "keel" && manifest["server"]["type"] == "binary" {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

fn load() -> Result<Config> {
    let dirs = app_dirs()?;
    let filename = "claude_desktop_config.json";
    let mut path = dirs[0].join(filename);
    let mut original = None;
    let mut ambiguous = false;
    let mut bundle = false;
    for dir in dirs {
        let candidate = dir.join(filename);
        if let Some(text) = hosts::read(&candidate)? {
            if let Some(first) = &original {
                ambiguous |= first != &text;
            } else {
                path = candidate;
                original = Some(text);
            }
        }
        bundle |= has_bundle(&dir)?;
    }
    let data = match &original {
        Some(text) => strict::decode(text.as_bytes()).context("Invalid Claude Desktop JSON")?,
        None => json!({}),
    };
    ensure!(
        data.is_object() && data.get("mcpServers").is_none_or(Value::is_object),
        "Expected Claude Desktop settings and mcpServers to be objects"
    );
    Ok(Config {
        path,
        original,
        data,
        ambiguous,
        bundle,
    })
}

fn executable() -> Result<String> {
    paths::canonicalize(env::current_exe()?)?
        .into_os_string()
        .into_string()
        .ok()
        .context("Expected a UTF-8 Keel executable path")
}

fn entry(command: &str, root: &str) -> Value {
    json!({"command": command, "args": ["desktop", "serve", "--repo", root]})
}

fn managed_root(server: &Value, command: &str) -> Option<PathBuf> {
    let root = server["args"][3].as_str()?;
    let path = Path::new(root);
    (path.is_absolute()
        && path.parent().is_some()
        && !path.components().any(|part| part == Component::ParentDir)
        && *server == entry(command, root))
    .then(|| path.to_owned())
}

fn program(command: &str) -> String {
    let file = command
        .rsplit(['/', '\\'])
        .next()
        .unwrap()
        .to_ascii_lowercase();
    file.strip_suffix(".exe").unwrap_or(&file).to_owned()
}

fn same_executable(command: &str, current: &str) -> bool {
    if !Path::new(command).is_absolute() {
        return false;
    }
    if cfg!(windows) {
        command
            .replace('/', "\\")
            .eq_ignore_ascii_case(&current.replace('/', "\\"))
    } else {
        command == current
    }
}

fn plain_entry(server: &Value) -> bool {
    server["args"] == json!(["mcp"])
        && server.get("env").is_none_or(|env| env == &json!({}))
        && server.get("type").is_none_or(|kind| kind == "stdio")
        && server.as_object().is_some_and(|fields| {
            fields.keys().all(|key| {
                matches!(
                    key.as_str(),
                    "command" | "args" | "type" | "env" | "enabled" | "disabled"
                )
            })
        })
}

fn magpie_bridge(command: &str) -> bool {
    let file = program(command);
    file == "magpie" || file.starts_with("magpie-") || file.starts_with("magpie_")
}

fn valid_server(server: &Value) -> bool {
    let fields = ["command", "url", "serverUrl"];
    fields.iter().any(|key| server.get(key).is_some())
        && fields.iter().all(|key| {
            server
                .get(key)
                .is_none_or(|value| value.as_str().is_some_and(|text| !text.trim().is_empty()))
        })
        && server.get("args").is_none_or(|args| {
            args.as_array()
                .is_some_and(|items| items.iter().all(Value::is_string))
        })
        && server.get("env").is_none_or(|env| {
            env.as_object()
                .is_some_and(|map| map.values().all(Value::is_string))
        })
        && server.get("disabled").is_none_or(Value::is_boolean)
        && server.get("enabled").is_none_or(Value::is_boolean)
}

#[derive(Default)]
struct Servers {
    direct: bool,
    plain_stdio: bool,
    magpie: bool,
    magpie_url: Option<String>,
    disabled: bool,
    alternative: bool,
}

fn servers(data: &Value, current: &str) -> Result<Servers> {
    let mut found = Servers::default();
    let mut keel_entries = 0;
    let Some(servers) = data["mcpServers"].as_object() else {
        return Ok(found);
    };
    for (name, server) in servers {
        ensure!(
            !name.trim().is_empty() && valid_server(server),
            "Malformed Claude Desktop MCP server settings"
        );
        let address = server
            .get("url")
            .or_else(|| server.get("serverUrl"))
            .and_then(Value::as_str);
        let command = server["command"].as_str().unwrap_or_default();
        let same = same_executable(command, current);
        let keel = name.eq_ignore_ascii_case("keel") || same || program(command) == "keel";
        let magpie = name.eq_ignore_ascii_case("magpie")
            || magpie_bridge(command)
            || address.is_some_and(|url| url.contains("/mcp/magpie/"))
            || (!keel
                && server["args"].as_array().is_some_and(|args| {
                    args.iter()
                        .filter_map(Value::as_str)
                        .any(|arg| arg.contains("/mcp/magpie/") || magpie_bridge(arg))
                }));
        if !keel && !magpie {
            continue;
        }
        if keel {
            keel_entries += 1;
        }
        found.alternative |= name != "keel";
        if server["disabled"] == true || server["enabled"] == false {
            found.disabled = true;
            continue;
        }
        found.direct |= keel && !command.is_empty();
        found.plain_stdio |= same && plain_entry(server);
        found.magpie |= magpie;
        if magpie && let Some(url) = address {
            found.magpie_url = Some(url.to_owned());
        }
    }
    found.plain_stdio &= keel_entries == 1 && !found.magpie;
    Ok(found)
}

pub(super) fn inspect() -> Result<Inspection> {
    let config = load()?;
    let command = executable()?;
    let found = servers(&config.data, &command)?;
    let direct_root = managed_root(&config.data["mcpServers"]["keel"], &command);
    let report = json!({
        "configPath": config.path, "configExists": config.original.is_some(),
        "ambiguous": config.ambiguous, "direct": found.direct, "managed": direct_root.is_some(),
        "magpie": found.magpie, "bundle": config.bundle, "disabled": found.disabled,
        "scope": "Claude Desktop configuration only; not confirmation of a running server."
    });
    Ok(Inspection {
        report,
        direct_root: direct_root
            .filter(|_| !config.ambiguous && !found.alternative && !config.bundle),
        magpie_url: found.magpie_url.filter(|_| !config.ambiguous),
        plain_stdio: found.plain_stdio && !config.ambiguous && !config.bundle,
    })
}

pub(super) fn edit(repo: Option<&Path>, dry_run: bool) -> Result<Value> {
    let mut config = load()?;
    ensure!(
        !config.ambiguous,
        "Multiple different Claude Desktop configuration files; resolve the conflict first"
    );
    let command = executable()?;
    let found = servers(&config.data, &command)?;
    let existing = config.data["mcpServers"].get("keel");
    ensure!(
        existing.is_none_or(|server| managed_root(server, &command).is_some()),
        "Refusing to change an unmanaged or modified Claude Desktop keel entry"
    );
    let change = if let Some(root) = repo {
        ensure!(
            !found.alternative && !config.bundle,
            "Another Keel server, Magpie bridge or Keel extension is already configured"
        );
        let desired = entry(
            &command,
            root.to_str().context("Expected a UTF-8 repository path")?,
        );
        ensure!(
            existing.is_none_or(|server| *server == desired),
            "Keel is configured for another repository; uninstall it before switching"
        );
        let missing = existing.is_none();
        if missing {
            config.data["mcpServers"]["keel"] = desired;
        }
        missing
    } else {
        config.data["mcpServers"]
            .as_object_mut()
            .and_then(|map| map.remove("keel"))
            .is_some()
    };
    if change {
        let text = format!("{}\n", serde_json::to_string_pretty(&config.data)?);
        ensure!(
            text.len() <= 4 * 1024 * 1024,
            "Updated Claude Desktop settings would exceed the read limit"
        );
        if !dry_run {
            ensure!(
                hosts::read(&config.path)? == config.original,
                "Claude Desktop configuration changed during planning"
            );
            paths::write_bytes(&config.path, text.as_bytes(), config.original.is_some())?;
        }
    }
    Ok(json!({
        "action": if repo.is_some() { "install" } else { "uninstall" },
        "configPath": config.path, "server": "keel", "transport": "stdio",
        "dryRun": dry_run, "wouldChange": change, "changed": change && !dry_run
    }))
}

#[test]
fn plain_probe_requires_one_enabled_current_binary_without_overrides() {
    let current = if cfg!(windows) {
        r"C:\Bin\keel.exe"
    } else {
        "/bin/keel"
    };
    let probe = |entries: Value| {
        servers(&json!({"mcpServers":entries}), current)
            .unwrap()
            .plain_stdio
    };
    let plain = json!({"command":current,"args":["mcp"]});
    assert!(probe(json!({"keel":plain})));
    assert!(probe(json!({"alias":plain,"other":{"command":"other"}})));
    if cfg!(windows) {
        assert!(probe(
            json!({"keel":{"command":"c:/bin/KEEL.EXE","args":["mcp"]}})
        ));
    }
    assert!(!probe(json!({"keel":plain,"alias":plain})));
    for (field, value) in [
        ("command", json!("keel")),
        ("command", json!(r"\\untrusted\share\keel.exe")),
        ("args", json!(["mcp", "--other"])),
        ("disabled", json!(true)),
        ("enabled", json!(false)),
        ("env", json!({"TOKEN":"PRIVATE"})),
        ("cwd", json!("other")),
    ] {
        let mut edited = plain.clone();
        edited[field] = value;
        assert!(!probe(json!({"keel":edited})));
    }
}
