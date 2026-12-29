use crate::paths;
use anyhow::{Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::{
    env, fs,
    path::{Path, PathBuf},
};

#[derive(Clone, Copy, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum SyncMem {
    #[default]
    Project,
    KeelOnly,
    Off,
}

#[derive(Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Layer {
    url: Option<String>,
    key: Option<String>,
    enabled: Option<bool>,
    compact_auto_sync: Option<bool>,
    sync_mem: Option<SyncMem>,
    watch: Option<bool>,
    timeout_ms: Option<u64>,
    ignore: Option<Vec<String>>,
    max_chars: Option<usize>,
}

pub(crate) struct Settings {
    pub url: String,
    pub key: String,
    pub enabled: bool,
    pub(super) explicitly_disabled: bool,
    pub compact_auto_sync: bool,
    pub sync_mem: SyncMem,
    pub watch: bool,
    pub timeout_ms: u64,
    pub ignore: Vec<String>,
    pub max_chars: usize,
    pub config_source: ConfigSource,
}

#[derive(Clone, Copy, Default, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
enum Source {
    Env,
    Local,
    User,
    #[default]
    None,
}

#[derive(Default, Serialize)]
pub(crate) struct ConfigSource {
    url: Source,
    key: Source,
}

impl ConfigSource {
    pub(super) fn local_credentials(&self) -> bool {
        self.url == Source::Local && self.key == Source::Local
    }
}

pub(crate) fn no_links(path: &Path) -> Result<()> {
    for ancestor in path.ancestors() {
        #[cfg(target_os = "macos")]
        if matches!(ancestor.to_str(), Some("/var" | "/tmp"))
            && fs::read_link(ancestor).is_ok_and(|target| {
                target == Path::new("private").join(ancestor.file_name().unwrap())
                    || target == Path::new("/private").join(ancestor.file_name().unwrap())
            })
        {
            continue;
        }
        match fs::symlink_metadata(ancestor) {
            Ok(meta) => ensure!(
                !paths::linked_entry(&meta),
                "context configuration/cache must not use symbolic links or reparse points"
            ),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => (),
            Err(_) => bail!("cannot inspect context configuration/cache path"),
        }
    }
    Ok(())
}

fn read(path: &Path, shared: bool, required: bool) -> Result<Layer> {
    no_links(path)?;
    let raw = match fs::read_to_string(path) {
        Ok(raw) => raw,
        Err(error) if !required && error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(Layer::default());
        }
        Err(_) => bail!("cannot read context configuration file"),
    };
    let data: yaml_serde::Value = yaml_serde::from_str(&raw)
        .map_err(|_| anyhow::anyhow!("invalid context configuration YAML"))?;
    let Some(context) = data.get("context") else {
        return Ok(Layer::default());
    };
    if shared {
        ensure!(
            context.get("key").is_none(),
            "context.key is forbidden in shared .keel/config.yaml; use local or user configuration"
        );
        ensure!(
            context.get("url").is_none(),
            "context.url is forbidden in shared .keel/config.yaml; use local or user configuration"
        );
        let mapping = context
            .as_mapping()
            .ok_or_else(|| anyhow::anyhow!("context must be a mapping"))?;
        ensure!(
            mapping.keys().all(|key| matches!(
                key.as_str(),
                Some("ignore" | "maxChars" | "syncMem" | "watch")
            )),
            "shared context allows only ignore, maxChars, syncMem and watch"
        );
    }
    yaml_serde::from_value(context.clone()).map_err(|_| anyhow::anyhow!("invalid context fields or types (expected url/key strings, enabled/watch booleans, syncMem project|keel_only|off, timeoutMs/maxChars integers)"))
}

impl Layer {
    fn overlay(&mut self, higher: Self, source: Source, origins: &mut ConfigSource) {
        if let Some(enabled) = higher.compact_auto_sync
            && (source != Source::Local || !enabled)
        {
            self.compact_auto_sync = Some(enabled);
        }
        if higher.url.is_some() {
            origins.url = source;
        }
        if higher.key.is_some() {
            origins.key = source;
        }
        macro_rules! merge { ($($field:ident),+) => { $(if higher.$field.is_some() { self.$field = higher.$field; })+ }; }
        merge!(
            url, key, enabled, sync_mem, watch, timeout_ms, ignore, max_chars
        );
    }
}

pub(crate) fn load(root: &Path) -> Result<Settings> {
    load_with_budget(root, None)
}

pub(super) fn request_timeout_ms(configured: Option<u64>, budget: Option<u64>) -> Result<u64> {
    let timeout = configured.unwrap_or(budget.unwrap_or(60_000));
    ensure!(
        (1..=120_000).contains(&timeout),
        "context.timeoutMs must be between 1 and 120000"
    );
    Ok(budget.map_or(timeout, |limit| timeout.min(limit)))
}

pub(super) fn load_with_budget(root: &Path, budget_ms: Option<u64>) -> Result<Settings> {
    let mut layer = read(&root.join(".keel/config.yaml"), true, false)?;
    let mut config_source = ConfigSource::default();
    if let Some(custom) = env::var_os("KEEL_CONTEXT_CONFIG") {
        layer.overlay(
            read(Path::new(&custom), false, true)?,
            Source::User,
            &mut config_source,
        );
    } else {
        if let Some(home) = paths::home_dir() {
            layer.overlay(
                read(&home.join(".config/keel/context.yaml"), false, false)?,
                Source::User,
                &mut config_source,
            );
        }
        if cfg!(windows)
            && let Some(appdata) = env::var_os("APPDATA").filter(|value| !value.is_empty())
        {
            layer.overlay(
                read(
                    &PathBuf::from(appdata).join("keel/context.yaml"),
                    false,
                    false,
                )?,
                Source::User,
                &mut config_source,
            );
        }
    }
    layer.overlay(
        read(&root.join(".keel/config.local.yaml"), false, false)?,
        Source::Local,
        &mut config_source,
    );
    if let Ok(url) = env::var("KEEL_CONTEXT_URL") {
        layer.url = Some(url);
        config_source.url = Source::Env;
    }
    if let Ok(key) = env::var("KEEL_CONTEXT_KEY") {
        layer.key = Some(key);
        config_source.key = Source::Env;
    }
    let url = layer.url.unwrap_or_default();
    let key = layer.key.unwrap_or_default();
    ensure!(
        !key.chars().any(char::is_control),
        "context.key contains invalid control characters"
    );
    if !url.is_empty() {
        let parsed = url::Url::parse(&url).map_err(|_| anyhow::anyhow!("invalid context.url"))?;
        ensure!(
            matches!(parsed.scheme(), "http" | "https")
                && parsed.host_str().is_some()
                && parsed.username().is_empty()
                && parsed.password().is_none()
                && parsed.query().is_none()
                && parsed.fragment().is_none(),
            "context.url must be an HTTP(S) base URL without credentials, query or fragment"
        );
    }
    Ok(Settings {
        enabled: layer.enabled.unwrap_or(true) && !url.is_empty() && !key.is_empty(),
        explicitly_disabled: layer.enabled == Some(false),
        compact_auto_sync: layer.compact_auto_sync.unwrap_or(true)
            && config_source.url != Source::Local
            && config_source.key != Source::Local
            && env::var_os("KEEL_COMPACT_AUTO_SYNC")
                .is_none_or(|value| matches!(value.to_str(), Some("1" | "on" | "true"))),
        url: url.trim_end_matches('/').to_owned(),
        key,
        sync_mem: layer.sync_mem.unwrap_or_default(),
        watch: layer.watch.unwrap_or(true),
        timeout_ms: request_timeout_ms(layer.timeout_ms, budget_ms)?,
        ignore: layer.ignore.unwrap_or_default(),
        max_chars: layer.max_chars.unwrap_or(12000),
        config_source,
    })
}

pub(crate) fn secret_files(root: &Path) -> Vec<PathBuf> {
    let mut files = vec![root.join(".keel/config.local.yaml")];
    if let Some(home) = paths::home_dir() {
        files.push(home.join(".config/keel/context.yaml"));
    }
    if cfg!(windows)
        && let Some(appdata) = env::var_os("APPDATA")
    {
        files.push(PathBuf::from(appdata).join("keel/context.yaml"));
    }
    if let Some(custom) = env::var_os("KEEL_CONTEXT_CONFIG") {
        files.push(PathBuf::from(custom));
    }
    files
        .into_iter()
        .filter_map(|path| paths::canonicalize(path).ok())
        .collect()
}
