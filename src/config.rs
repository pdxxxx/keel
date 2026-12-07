use crate::paths::{posix, trim};
use anyhow::{Result, ensure};
use std::collections::HashSet;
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
    pub command: String,
    pub cwd: Option<String>,
    pub paths: Vec<String>,
    pub timeout_ms: u64,
    pub max_output_chars: usize,
    pub serial: bool,
    pub group: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RepoLink {
    pub name: String,
    pub path: String,
}

#[derive(Debug, Default)]
pub(crate) struct Config {
    pub gates: Vec<Gate>,
    pub sources: Vec<String>,
    pub jobs: Jobs,
    pub repos: Vec<RepoLink>,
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

pub(crate) fn inspect(root: &Path) -> Result<(Config, Vec<String>)> {
    let raw = std::fs::read_to_string(root.join(".keel/config.yaml"))?;
    let data: Value = yaml_serde::from_str(&raw)?;
    let mut schema = Schema::default();
    let mut config = Config::default();
    let mut names = HashSet::new();
    schema.object(&data, "config", &["version", "verify", "memory", "repos"]);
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
                    "group",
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
            let serial = match item.get("serial") {
                None => false,
                Some(Value::Bool(value)) => *value,
                Some(_) => {
                    schema
                        .errors
                        .push(format!("{path}.serial: expected a boolean"));
                    false
                }
            };
            config.gates.push(Gate {
                name,
                serial,
                group: item.get("group").map(|_| schema.text(item, "group", &path)),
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
        if !schema.object(item, &field, &["name", "path"]) {
            continue;
        }
        let name = schema.text(item, "name", &field);
        let path = schema.text(item, "path", &field);
        if !name.is_empty() && !repo_names.insert(name.clone()) {
            schema
                .errors
                .push(format!("{field}.name: duplicate repository alias `{name}`"));
        }
        config.repos.push(RepoLink { name, path });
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
