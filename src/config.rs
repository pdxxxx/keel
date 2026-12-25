use crate::paths::{posix, trim};
use anyhow::{Result, ensure};
use std::collections::{BTreeMap, HashSet};
use std::{fs, io};
use std::path::Path;
use std::{num::NonZeroUsize, str::FromStr};
use yaml_serde::Value;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Jobs {
    #[default]
    Auto,
    Fixed(NonZeroUsize),
}

impl FromStr for Jobs {
    type Err = &'static str;
    fn from_str(value: &str) -> std::result::Result<Self, Self::Err> {
        if value == "auto" {
            return Ok(Self::Auto);
        }
        value
            .parse::<NonZeroUsize>()
            .map(Self::Fixed)
            .map_err(|_| "expected auto or a positive integer")
    }
}

impl<'de> serde::Deserialize<'de> for Jobs {
    fn deserialize<D: serde::Deserializer<'de>>(input: D) -> std::result::Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(untagged)]
        enum Input {
            Count(NonZeroUsize),
            Mode(String),
        }
        match <Input as serde::Deserialize>::deserialize(input)? {
            Input::Count(count) => Ok(Self::Fixed(count)),
            Input::Mode(mode) if mode == "auto" => Ok(Self::Auto),
            Input::Mode(_) => Err(serde::de::Error::custom(
                "expected auto or a positive integer",
            )),
        }
    }
}

impl Jobs {
    pub(crate) fn resolve(self, gates: usize) -> usize {
        let max = match self {
            Self::Auto => std::thread::available_parallelism().map_or(1, NonZeroUsize::get),
            Self::Fixed(count) => count.get(),
        };
        max.min(gates)
    }
}

#[derive(Debug, PartialEq)]
pub(crate) struct Gate {
    pub name: String,
    pub required: bool,
    pub command: String,
    pub cwd: Option<String>,
    pub paths: Vec<String>,
    pub timeout_ms: u64,
    pub max_output_chars: usize,
    pub serial: bool,
    pub group: Option<String>,
    pub env: BTreeMap<String, String>,
    pub os: Option<Vec<String>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RepoLink {
    pub name: String,
    pub path: String,
}

#[derive(Debug)]
pub(crate) struct Contract {
    pub name: String,
    pub changes: Vec<String>,
    pub verify: Vec<(String, String)>,
}

#[derive(Debug, PartialEq)]
pub(crate) struct Hooks {
    pub reminder: bool,
    pub repo_signals: bool,
    pub git_timeout_ms: u64,
}

impl Default for Hooks {
    fn default() -> Self {
        Self {
            reminder: true,
            repo_signals: true,
            git_timeout_ms: 200,
        }
    }
}

#[derive(Debug, Default)]
pub(crate) struct Config {
    pub hooks: Hooks,
    pub gates: Vec<Gate>,
    pub sources: Vec<String>,
    pub jobs: Jobs,
    pub repos: Vec<RepoLink>,
    pub required_repos: Vec<String>,
    pub contracts: Vec<Contract>,
}

pub(crate) fn glob_paths(value: &Value) -> Vec<String> {
    value
        .as_sequence()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(trim)
        .filter(|path| !path.is_empty())
        .map(posix)
        .collect()
}

#[derive(Default)]
struct Schema {
    errors: Vec<String>,
}

impl Schema {
    fn hooks(&mut self, data: &Value, hooks: &mut Hooks) {
        let Some(values) = data.get("hooks") else {
            return;
        };
        if !self.object(
            values,
            "hooks",
            &["reminder", "repoSignals", "gitTimeoutMs"],
        ) {
            return;
        }
        if values.get("reminder").is_some() {
            hooks.reminder = self.boolean(values, "reminder", "hooks");
        }
        if values.get("repoSignals").is_some() {
            hooks.repo_signals = self.boolean(values, "repoSignals", "hooks");
        }
        hooks.git_timeout_ms = self.limit(values, "gitTimeoutMs", "hooks", hooks.git_timeout_ms);
    }

    fn boolean(&mut self, data: &Value, key: &str, path: &str) -> bool {
        match data.get(key) {
            None => false,
            Some(Value::Bool(value)) => *value,
            Some(_) => {
                self.errors
                    .push(format!("{path}.{key}: expected a boolean"));
                false
            }
        }
    }

    fn object(&mut self, data: &Value, path: &str, fields: &[&str]) -> bool {
        let Some(map) = data.as_mapping() else {
            self.errors.push(format!("{path}: expected a mapping"));
            return false;
        };
        for key in map.keys() {
            let key = key.as_str().unwrap_or("<non-string>");
            if !fields.contains(&key) {
                self.errors.push(format!("{path}.{key}: unknown field"));
            }
        }
        true
    }

    fn array<'a>(&mut self, data: &'a Value, key: &str, path: &str) -> &'a [Value] {
        match data.get(key) {
            Some(Value::Sequence(items)) => items,
            None => &[],
            Some(_) => {
                self.errors.push(format!("{path}.{key}: expected an array"));
                &[]
            }
        }
    }

    fn strings(&mut self, data: &Value, key: &str, path: &str) -> Vec<String> {
        self.array(data, key, path)
            .iter()
            .enumerate()
            .filter_map(|(index, value)| {
                if let Some(text) = value.as_str().map(trim).filter(|s| !s.is_empty()) {
                    return Some(text.to_owned());
                }
                self.errors.push(format!(
                    "{path}.{key}[{index}]: expected a non-empty string"
                ));
                None
            })
            .collect()
    }

    fn text(&mut self, data: &Value, key: &str, path: &str) -> String {
        if let Some(text) = data[key].as_str().map(trim).filter(|s| !s.is_empty()) {
            return text.to_owned();
        }
        self.errors
            .push(format!("{path}.{key}: expected a non-empty string"));
        String::new()
    }

    fn limit(&mut self, data: &Value, key: &str, path: &str, default: u64) -> u64 {
        if let Some(value) = data.get(key) {
            if let Some(count) = value.as_u64().filter(|n| usize::try_from(*n).is_ok()) {
                return count;
            }
            self.errors
                .push(format!("{path}.{key}: expected a non-negative integer"));
        }
        default
    }
}

pub(crate) const LOCAL_NAME: &str = "config.local.yaml";
pub(crate) const LOCAL_PATH: &str = ".keel/config.local.yaml";

fn optional_metadata(path: &Path) -> Result<Option<fs::Metadata>> {
    match fs::symlink_metadata(path) {
        Ok(metadata) => Ok(Some(metadata)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => anyhow::bail!("cannot inspect local configuration ({:?})", error.kind()),
    }
}

pub(crate) fn local_present(root: &Path) -> Result<bool> {
    let Some(parent) = optional_metadata(&root.join(".keel"))? else { return Ok(false) };
    ensure!(parent.is_dir() && !crate::paths::linked_entry(&parent), "expected a real .keel directory, not a link");
    let Some(file) = optional_metadata(&root.join(LOCAL_PATH))? else { return Ok(false) };
    ensure!(file.is_file() && !crate::paths::linked_entry(&file), "expected a regular local configuration file, not a link");
    Ok(true)
}

fn apply_local(root: &Path, config: &mut Config, errors: &mut Vec<String>) {
    let data = (|| -> Result<Option<Value>> {
        if !local_present(root)? { return Ok(None); }
        let raw = fs::read_to_string(root.join(LOCAL_PATH))
            .map_err(|error| anyhow::anyhow!("cannot read regular file ({:?})", error.kind()))?;
        yaml_serde::from_str(&raw).map(Some).map_err(|_| anyhow::anyhow!("invalid YAML"))
    })();
    let data = match data {
        Ok(Some(data)) => data,
        Ok(None) => return,
        Err(error) => {
            errors.push(format!("config.local.yaml: {error}"));
            return;
        }
    };
    let mut schema = Schema::default();
    if schema.object(&data, "config", &["repos", "verify", "memory", "hooks", "context"]) {
        schema.hooks(&data, &mut config.hooks);
        let mut names = HashSet::new();
        for (index, item) in schema.array(&data, "repos", "config").iter().enumerate() {
            let field = format!("config.repos[{index}]");
            if !schema.object(item, &field, &["name", "path"]) { continue; }
            let name = schema.text(item, "name", &field);
            let path = schema.text(item, "path", &field);
            if !name.is_empty() && !names.insert(name.clone()) {
                schema.errors.push(format!("{field}.name: duplicate repository alias"));
            }
            if let Some(existing) = config.repos.iter_mut().find(|item| item.name == name) {
                existing.path = path;
            } else {
                config.repos.push(RepoLink { name, path });
            }
        }
        if let Some(verify) = data.get("verify")
            && schema.object(verify, "verify", &["jobs"])
            && let Some(value) = verify.get("jobs")
        {
            match value {
                Value::String(mode) if mode == "auto" => config.jobs = Jobs::Auto,
                value => match value.as_u64().and_then(|n| usize::try_from(n).ok()).and_then(NonZeroUsize::new) {
                    Some(n) => config.jobs = Jobs::Fixed(n),
                    None => schema.errors.push("verify.jobs: expected auto or a positive integer".into()),
                },
            }
        }
        if let Some(memory) = data.get("memory")
            && schema.object(memory, "memory", &["sources"])
        {
            config.sources.extend(schema.strings(memory, "sources", "memory"));
            let mut seen = HashSet::new();
            config.sources.retain(|source| {
                let path = Path::new(source);
                let normalized = crate::paths::resolve(root, path).unwrap_or_else(|_| path.to_owned());
                seen.insert(normalized)
            });
        }
    }
    errors.extend(schema.errors.into_iter().map(|error| format!("config.local.yaml: {error}")));
}

fn gate_env(gate: &Value, path: &str, schema: &mut Schema) -> BTreeMap<String, String> {
    let mut env = BTreeMap::new();
    let Some(value) = gate.get("env") else { return env };
    let Some(map) = value.as_mapping() else {
        schema.errors.push(format!("{path}.env: expected a mapping"));
        return env;
    };
    for (index, (key, value)) in map.iter().enumerate() {
        let key = key.as_str().filter(|s| !s.is_empty() && !s.contains(['=', '\0']));
        let value = value.as_str().filter(|s| !s.contains('\0'));
        if let (Some(key), Some(value)) = (key, value) {
            env.insert(key.to_owned(), value.to_owned());
        } else {
            schema.errors.push(format!("{path}.env[{index}]: expected a non-empty string key without '=' or NUL, and a string value without NUL"));
        }
    }
    env
}

fn gate_os(gate: &Value, path: &str, schema: &mut Schema) -> Option<Vec<String>> {
    gate.get("os")?;
    let mut platforms = Vec::new();
    for (index, value) in schema.array(gate, "os", path).iter().enumerate() {
        match value.as_str() {
            Some(os @ ("windows" | "macos" | "linux" | "unix")) => platforms.push(os.to_owned()),
            _ => schema.errors.push(format!("{path}.os[{index}]: expected windows, macos, linux, or unix")),
        }
    }
    Some(platforms)
}

pub(crate) fn inspect(root: &Path) -> Result<(Config, Vec<String>)> {
    let raw = std::fs::read_to_string(root.join(".keel/config.yaml"))?;
    let data: Value = yaml_serde::from_str(&raw)?;
    let mut schema = Schema::default();
    let mut config = Config::default();
    let mut names = HashSet::new();
    schema.object(
        &data,
        "config",
        &["version", "verify", "memory", "repos", "contracts", "hooks", "context"],
    );
    schema.hooks(&data, &mut config.hooks);
    if data
        .get("version")
        .is_some_and(|value| value.as_u64() != Some(1))
    {
        schema
            .errors
            .push("config.version: expected schema version 1".into());
    }
    if let Some(verify) = data.get("verify")
        && schema.object(verify, "verify", &["gates", "jobs"])
    {
        if let Some(value) = verify.get("jobs") {
            match value {
                Value::String(mode) if mode == "auto" => {}
                _ => match value
                    .as_u64()
                    .and_then(|n| usize::try_from(n).ok())
                    .and_then(NonZeroUsize::new)
                {
                    Some(n) => config.jobs = Jobs::Fixed(n),
                    None => schema
                        .errors
                        .push("verify.jobs: expected auto or a positive integer".into()),
                },
            }
        }
        for (index, item) in schema.array(verify, "gates", "verify").iter().enumerate() {
            let path = format!("verify.gates[{index}]");
            if !schema.object(
                item,
                &path,
                &[
                    "name",
                    "command",
                    "cwd",
                    "paths",
                    "timeoutMs",
                    "maxOutputChars",
                    "serial",
                    "required",
                    "group",
                    "env",
                    "os",
                ],
            ) {
                continue;
            }
            let name = schema.text(item, "name", &path);
            if !name.is_empty() && !names.insert(name.clone()) {
                schema
                    .errors
                    .push(format!("{path}.name: duplicate gate `{name}`"));
            }
            config.gates.push(Gate {
                name,
                serial: schema.boolean(item, "serial", &path),
                required: schema.boolean(item, "required", &path),
                group: item.get("group").map(|_| schema.text(item, "group", &path)),
                env: gate_env(item, &path, &mut schema),
                os: gate_os(item, &path, &mut schema),
                command: schema.text(item, "command", &path),
                cwd: item.get("cwd").map(|_| schema.text(item, "cwd", &path)),
                paths: schema
                    .strings(item, "paths", &path)
                    .iter()
                    .map(|s| posix(s))
                    .collect(),
                timeout_ms: schema.limit(item, "timeoutMs", &path, 120_000),
                max_output_chars: schema.limit(item, "maxOutputChars", &path, 16_000) as usize,
            });
        }
    }
    if let Some(memory) = data.get("memory")
        && schema.object(memory, "memory", &["sources"])
    {
        config.sources = schema.strings(memory, "sources", "memory");
    }
    let mut repo_names = HashSet::new();
    for (index, item) in schema.array(&data, "repos", "config").iter().enumerate() {
        let field = format!("config.repos[{index}]");
        if !schema.object(item, &field, &["name", "path", "required"]) {
            continue;
        }
        let name = schema.text(item, "name", &field);
        let path = schema.text(item, "path", &field);
        if !name.is_empty() && !repo_names.insert(name.clone()) {
            schema
                .errors
                .push(format!("{field}.name: duplicate repository alias `{name}`"));
        }
        if schema.boolean(item, "required", &field) {
            config.required_repos.push(name.clone());
        }
        config.repos.push(RepoLink { name, path });
    }
    let mut contracts = HashSet::new();
    if repo_names.contains("self")
        && (data.get("contracts").is_some()
            || config.required_repos.iter().any(|name| name == "self"))
    {
        schema
            .errors
            .push("config.repos: self is reserved for the primary repository in contracts".into());
    }
    for (index, item) in schema
        .array(&data, "contracts", "config")
        .iter()
        .enumerate()
    {
        let field = format!("contracts[{index}]");
        if !schema.object(item, &field, &["name", "changes", "verify"]) {
            continue;
        }
        let name = schema.text(item, "name", &field);
        if !contracts.insert(name.clone()) {
            schema
                .errors
                .push(format!("{field}.name: duplicate contract `{name}`"));
        }
        let changes = schema.strings(item, "changes", &field);
        let mut verify = Vec::new();
        for target in schema.strings(item, "verify", &field) {
            let (repo, gate) = target.split_once(':').unwrap_or(("self", &target));
            if gate.is_empty()
                || (repo == "self" && !names.contains(gate))
                || (repo != "self" && !repo_names.contains(repo))
            {
                schema.errors.push(format!(
                    "{field}.verify: unknown repository or gate `{target}`"
                ));
            }
            verify.push((repo.to_owned(), gate.to_owned()));
        }
        if changes.is_empty() || verify.is_empty() {
            schema
                .errors
                .push(format!("{field}: changes and verify must be nonempty"));
        }
        config.contracts.push(Contract {
            name,
            changes,
            verify,
        });
    }
    apply_local(root, &mut config, &mut schema.errors);
    if let Err(error) = crate::context_client::settings::load(root) {
        schema.errors.push(error.to_string());
    }
    Ok((config, schema.errors))
}

pub(crate) fn load(root: &Path) -> Result<Config> {
    if !root.join(".keel/config.yaml").try_exists()? {
        return Ok(Config::default());
    }
    let (config, errors) = inspect(root)?;
    ensure!(
        errors.is_empty(),
        "Invalid .keel/config.yaml: {}",
        errors.join("; ")
    );
    Ok(config)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn hook_fields_are_strict_and_local_overrides_are_independent() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let file = root.join(".keel/config.yaml");
        fs::create_dir(root.join(".keel")).unwrap();
        fs::write(&file, "version: 1").unwrap();
        let hooks = load(root).unwrap().hooks;
        assert!(hooks.reminder && hooks.repo_signals);
        assert_eq!(hooks.git_timeout_ms, 200);
        fs::write(&file, "hooks: {reminder: false, gitTimeoutMs: 30}").unwrap();
        fs::write(root.join(LOCAL_PATH), "hooks: {repoSignals: false}").unwrap();
        let hooks = load(root).unwrap().hooks;
        assert!(!hooks.reminder && !hooks.repo_signals);
        assert_eq!(hooks.git_timeout_ms, 30);
        fs::write(
            root.join(LOCAL_PATH),
            "hooks: {reminder: true, gitTimeoutMs: 0}",
        )
        .unwrap();
        let hooks = load(root).unwrap().hooks;
        assert!(hooks.reminder && hooks.repo_signals);
        assert_eq!(hooks.git_timeout_ms, 0);
        fs::write(&file, "hooks: {reminder: 1, typo: true}").unwrap();
        fs::write(
            root.join(LOCAL_PATH),
            "hooks: {repoSignals: 'false', gitTimeoutMs: -1, bad: 0}",
        )
        .unwrap();
        let errors = inspect(root).unwrap().1;
        assert_eq!(errors.len(), 5, "{errors:?}");
        assert_eq!(
            errors
                .iter()
                .filter(|e| e.starts_with("config.local.yaml:"))
                .count(),
            3
        );
    }

    #[test]
    fn gate_limits_distinguish_zero_from_missing_and_invalid_values() {
        let repo = tempfile::tempdir().unwrap();
        fs::create_dir(repo.path().join(".keel")).unwrap();
        fs::write(repo.path().join(".keel/config.yaml"), "verify:\n  gates:\n  - {name: none, command: echo, timeoutMs: 0, maxOutputChars: 0}\n  - {name: cap, command: echo}\n  - {name: custom, command: echo, timeoutMs: 25, maxOutputChars: 3}\n").unwrap();
        let limits: Vec<_> = load(repo.path())
            .unwrap()
            .gates
            .iter()
            .map(|gate| (gate.timeout_ms, gate.max_output_chars))
            .collect();
        assert_eq!(limits, [(0, 0), (120000, 16000), (25, 3)]);
    }

    #[test]
    fn gate_paths_use_rule_globs_and_empty_paths_are_global() {
        let repo = tempfile::tempdir().unwrap();
        fs::create_dir(repo.path().join(".keel")).unwrap();
        fs::write(repo.path().join(".keel/config.yaml"), "verify:\n  gates:\n    - {name: api, command: run, paths: [' ./src\\api\\** ']}\n    - {name: empty, command: run, paths: []}\n    - {name: global, command: run}\n").unwrap();
        let gates = load(repo.path()).unwrap().gates;
        assert_eq!(gates[0].paths, ["src/api/**"]);
        assert!(gates[1].paths.is_empty() && gates[2].paths.is_empty());
    }

    #[test]
    fn invalid_config_reports_all_fields_before_any_gate_executes() {
        let temp = tempfile::tempdir().unwrap();
        assert!(load(temp.path()).unwrap().gates.is_empty());
        fs::create_dir(temp.path().join(".keel")).unwrap();
        let file = temp.path().join(".keel/config.yaml");
        fs::write(&file, "verify:\n  gates: [null, {name: ignored}, {name: ' ok ', command: ' echo ok ', cwd: ' '} ]\nmemory: {sources: [null, 123, ' ', ' notes ']}\n").unwrap();
        assert_eq!(inspect(temp.path()).unwrap().1.len(), 6);
        assert!(load(temp.path()).is_err());
        fs::write(&file, "verify: [unclosed").unwrap();
        assert!(load(temp.path()).is_err());
    }
    #[test]
    fn repository_links_are_optional_and_strict() {
        let repo = tempfile::tempdir().unwrap();
        assert!(load(repo.path()).unwrap().repos.is_empty());
        fs::create_dir(repo.path().join(".keel")).unwrap();
        let config = repo.path().join(".keel/config.yaml");
        fs::write(&config, "repos: [{name: sdk, path: ../sdk}]").unwrap();
        assert_eq!(load(repo.path()).unwrap().repos[0].name, "sdk");
        fs::write(&config, "repos: [{name: sdk, path: ../sdk}, {name: sdk, path: ' ', extra: true}, {name: '', path: ../x}]").unwrap();
        let (_, errors) = inspect(repo.path()).unwrap();
        assert_eq!(errors.len(), 4);
        assert!(
            errors
                .iter()
                .any(|e| e.contains("duplicate repository alias"))
        );
    }

    #[test]
    fn local_config_merges_only_supported_values_and_preserves_order() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        fs::create_dir(root.join(".keel")).unwrap();
        fs::write(root.join(".keel/config.yaml"), "repos: [{name: api, path: ../api}, {name: sdk, path: ../sdk}]\nverify: {jobs: 1, gates: [{name: check, command: echo}]}\nmemory: {sources: [docs, shared]}").unwrap();
        fs::write(root.join(LOCAL_PATH), "repos: [{name: api, path: ../local-api}, {name: extra, path: ../extra}]\nverify: {jobs: auto}\nmemory: {sources: [shared, './docs', private, private]}").unwrap();
        let config = load(root).unwrap();
        assert_eq!(config.jobs, Jobs::Auto);
        assert_eq!(config.gates.len(), 1);
        assert_eq!(config.sources, ["docs", "shared", "private"]);
        assert_eq!(
            config.repos.iter().map(|link| (link.name.as_str(), link.path.as_str())).collect::<Vec<_>>(),
            [("api", "../local-api"), ("sdk", "../sdk"), ("extra", "../extra")]
        );

        fs::write(root.join(LOCAL_PATH), "version: 1\nverify: {jobs: 0, gates: []}\nmemory: {sources: false}\nrepos: [{name: duplicate, path: first}, {name: duplicate, path: second}]").unwrap();
        let errors = inspect(root).unwrap().1;
        assert_eq!(errors.len(), 5, "{errors:?}");
        assert!(errors.iter().all(|error| error.starts_with("config.local.yaml:")));
        assert!(load(root).is_err());
    }

    #[test]
    fn platform_and_environment_gate_schema_are_strict_and_redacted() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        fs::create_dir(root.join(".keel")).unwrap();
        let file = root.join(".keel/config.yaml");
        fs::write(&file, "verify: {gates: [{name: gate, command: echo, env: {ONE: word, EMPTY: ''}, os: [unix, windows]}]}").unwrap();
        let config = load(root).unwrap();
        assert_eq!(config.gates[0].env["ONE"], "word");
        assert_eq!(config.gates[0].env["EMPTY"], "");
        assert_eq!(config.gates[0].os.as_deref().unwrap(), ["unix", "windows"]);
        fs::write(&file, "verify: {gates: [{name: gate, command: echo, env: {'A=B': private, GOOD: 12}, os: [plan9, false]}]}").unwrap();
        let errors = inspect(root).unwrap().1;
        assert_eq!(errors.len(), 4, "{errors:?}");
        assert!(!errors.join(" ").contains("private"));
    }

    #[cfg(unix)]
    #[test]
    fn local_configuration_link_is_refused_without_reading_the_link_target() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        fs::create_dir(root.join(".keel")).unwrap();
        fs::write(root.join(".keel/config.yaml"), "version: 1").unwrap();
        let other = root.join("other");
        fs::write(&other, "not YAML: : redacted").unwrap();
        std::os::unix::fs::symlink(&other, root.join(LOCAL_PATH)).unwrap();
        let errors = inspect(root).unwrap().1;
        assert_eq!(errors.len(), 2);
        assert!(errors[0].starts_with("config.local.yaml:"));
        assert!(errors[0].contains("not a link"));
        assert!(!errors[0].contains("redacted"));
        assert!(errors[1].contains("symbolic links"));
        assert!(!errors[1].contains("redacted"));
    }

    #[test]
    fn concurrency_settings_are_strict_and_opt_in_per_gate() {
        assert_eq!("auto".parse::<Jobs>().unwrap(), Jobs::Auto);
        assert_eq!(
            serde_json::from_value::<Jobs>(serde_json::json!(2))
                .unwrap()
                .resolve(8),
            2
        );
        assert!(serde_json::from_value::<Jobs>(serde_json::json!(0)).is_err());
        let temp = tempfile::tempdir().unwrap();
        fs::create_dir(temp.path().join(".keel")).unwrap();
        let file = temp.path().join(".keel/config.yaml");
        fs::write(
            &file,
            "verify: {jobs: 2, gates: [{name: gate, command: echo, serial: true, group: tests}]}",
        )
        .unwrap();
        let config = load(temp.path()).unwrap();
        assert_eq!(config.jobs.resolve(5), 2);
        assert!(config.gates[0].serial);
        assert_eq!(config.gates[0].group.as_deref(), Some("tests"));
        fs::write(
            &file,
            "verify: {jobs: 0, gates: [{name: gate, command: echo, serial: auto, group: 5}]}",
        )
        .unwrap();
        assert_eq!(inspect(temp.path()).unwrap().1.len(), 3);
    }
}
