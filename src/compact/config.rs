use super::Profile;
use serde::Deserialize;
use std::env;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct CustomFilter {
    pub name: String,
    pub match_command: String,
    pub strip_lines: Vec<String>,
    pub keep_lines: Vec<String>,
    pub max_lines: Option<usize>,
    pub max_line_chars: Option<usize>,
    pub head_lines: Option<usize>,
    pub tail_lines: Option<usize>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(default)]
pub struct CompactConfig {
    pub profile: Option<String>,
    pub footer: bool,
    pub max_cache_mb: u64,
    pub max_rg_per_file: usize,
    pub max_rg_total: usize,
    pub max_diff_lines: usize,
    pub max_diff_context: usize,
    pub max_log_entries: usize,
    pub max_fs_entries: usize,
    pub max_generic_lines: usize,
    pub max_line_chars: usize,
    pub passthrough_commands: Vec<String>,
    pub custom_filters: Vec<CustomFilter>,
}

impl Default for CompactConfig {
    fn default() -> Self {
        Self {
            profile: Some("compact".into()),
            footer: true,
            max_cache_mb: 256,
            max_rg_per_file: 6,
            max_rg_total: 45,
            max_diff_lines: 120,
            max_diff_context: 1,
            max_log_entries: 25,
            max_fs_entries: 60,
            max_generic_lines: 60,
            max_line_chars: 200,
            passthrough_commands: Vec::new(),
            custom_filters: Vec::new(),
        }
    }
}

fn read(path: &Path) -> Option<toml::Table> {
    if !path.is_file() {
        return None;
    }
    let table: toml::Table = std::fs::read_to_string(path).ok()?.parse().ok()?;
    // Reject a malformed layer before it can invalidate inherited settings.
    let config: CompactConfig = table.clone().try_into().ok()?;
    config.profile.as_deref()?.parse::<Profile>().ok()?;
    Some(table)
}

impl CompactConfig {
    /// An explicit file replaces the user file. Project keys overlay only
    /// those settings they specify, replacing lists as a unit.
    #[allow(
        dead_code,
        reason = "configuration entry point for the runner integration"
    )]
    pub fn load(root: Option<&Path>) -> Self {
        let paths = [
            env::var_os("KEEL_COMPACT_CONFIG").map(PathBuf::from),
            crate::paths::home_dir().map(|home| home.join(".config/keel/compact.toml")),
            #[cfg(windows)]
            env::var_os("APPDATA")
                .filter(|p| !p.is_empty())
                .map(|p| PathBuf::from(p).join("keel/compact.toml")),
        ];
        let mut table = paths
            .iter()
            .flatten()
            .find_map(|p| read(p))
            .unwrap_or_default();
        if let Some(overlay) = root.and_then(|dir| read(&dir.join(".keel/compact.toml"))) {
            table.extend(overlay);
        }
        table.try_into().unwrap_or_default()
    }

    pub fn effective_profile(&self) -> Profile {
        env::var("KEEL_COMPACT_PROFILE")
            .ok()
            .as_deref()
            .or(self.profile.as_deref())
            .and_then(|p| p.parse().ok())
            .unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, process::Command};

    #[test]
    fn profile_names_and_defaults() {
        let config: CompactConfig = toml::from_str("").unwrap();
        assert_eq!(config.profile.as_deref(), Some("compact"));
        assert!(config.footer);
        assert_eq!(
            (
                config.max_cache_mb,
                config.max_rg_per_file,
                config.max_rg_total
            ),
            (256, 6, 45)
        );
        assert_eq!(
            (
                config.max_diff_lines,
                config.max_diff_context,
                config.max_log_entries
            ),
            (120, 1, 25)
        );
        assert_eq!(
            (
                config.max_fs_entries,
                config.max_generic_lines,
                config.max_line_chars
            ),
            (60, 60, 200)
        );
        assert!(config.passthrough_commands.is_empty() && config.custom_filters.is_empty());
        for p in [
            Profile::Compact,
            Profile::Safe,
            Profile::Balanced,
            Profile::Aggressive,
            Profile::Full,
        ] {
            assert_eq!(format!("{p:?}").to_ascii_lowercase().parse(), Ok(p));
        }
        for invalid in ["", "unknown", "Aggressive", "balanced "] {
            assert!(invalid.parse::<Profile>().is_err());
        }
    }

    // Exercise real environment precedence without mutating the process-wide
    // environment shared with the parallel formatter tests.
    #[test]
    fn layers_and_env() {
        if let Ok(case) = env::var("KEEL_TEST_CONFIG_LAYER") {
            let c = CompactConfig::load(Some(Path::new(".")));
            let expected = match case.as_str() {
                "missing" => (256, true, 6, Profile::Compact),
                "home" => (80, true, 6, Profile::Balanced),
                "appdata" => (90, true, 6, Profile::Compact),
                "explicit" => (123, false, 8, Profile::Aggressive),
                "override" => (123, false, 8, Profile::Full),
                "bad-overlay" => (123, true, 6, Profile::Safe),
                _ => unreachable!(),
            };
            assert_eq!(
                (
                    c.max_cache_mb,
                    c.footer,
                    c.max_rg_per_file,
                    c.effective_profile()
                ),
                expected
            );
            return;
        }
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let explicit = root.join("env.toml");
        let project = root.join(".keel/compact.toml");
        let check = |case| {
            let mut child = Command::new(env::current_exe().unwrap());
            child
                .args([
                    "--exact",
                    "compact::config::tests::layers_and_env",
                    "--nocapture",
                ])
                .current_dir(root)
                .env("KEEL_TEST_CONFIG_LAYER", case)
                .env("HOME", root)
                .env("USERPROFILE", root)
                .env("APPDATA", root)
                .env("KEEL_COMPACT_CONFIG", &explicit)
                .env_remove("KEEL_COMPACT_PROFILE");
            if case == "override" {
                child.env("KEEL_COMPACT_PROFILE", "full");
            }
            let output = child.output().unwrap();
            assert!(
                output.status.success()
                    && String::from_utf8_lossy(&output.stdout).contains("1 passed"),
                "{case}: {}",
                String::from_utf8_lossy(&output.stderr)
            );
        };
        check("missing");
        #[cfg(windows)]
        {
            fs::create_dir(root.join("keel")).unwrap();
            fs::write(root.join("keel/compact.toml"), "max_cache_mb=90").unwrap();
            check("appdata");
        }
        fs::create_dir_all(root.join(".config/keel")).unwrap();
        fs::write(
            root.join(".config/keel/compact.toml"),
            "profile='balanced'\nmax_cache_mb=80",
        )
        .unwrap();
        fs::write(&explicit, "broken = [").unwrap();
        check("home");
        fs::write(&explicit, "profile='safe'\nmax_cache_mb=123").unwrap();
        fs::create_dir(root.join(".keel")).unwrap();
        fs::write(
            &project,
            "profile='aggressive'\nmax_rg_per_file=8\nfooter=false",
        )
        .unwrap();
        check("explicit");
        check("override");
        for bad in ["max_rg_total=-1", "footer=0", "profile='typo'", "["] {
            fs::write(&project, bad).unwrap();
            check("bad-overlay");
        }
    }
}
