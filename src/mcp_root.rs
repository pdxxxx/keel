use crate::paths::{RootSelection, find_repo, nearest_repo, select_root, trim};
use anyhow::{Result, bail, ensure};
use serde_json::Value;
use std::path::{Path, PathBuf};
use url::Url;

#[cfg(windows)]
use dunce::canonicalize;
#[cfg(not(windows))]
use std::fs::canonicalize;

fn real_directory(directory: &Path, raw: &str) -> Result<PathBuf> {
    match canonicalize(directory) {
        Ok(real) if real.is_dir() => Ok(real),
        _ => bail!("Invalid root directory: {raw}"),
    }
}

fn file_uri(raw: &str) -> Option<PathBuf> {
    if !raw.get(..7)?.eq_ignore_ascii_case("file://") {
        return None;
    }
    let url = Url::parse(raw).ok()?;
    if url.query().is_some()
        || url.fragment().is_some()
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return None;
    }
    let path = url.path().as_bytes();
    for (index, byte) in path.iter().enumerate() {
        if *byte == b'%' {
            let escape = path.get(index + 1..index + 3)?;
            if !escape.iter().all(u8::is_ascii_hexdigit)
                || escape.eq_ignore_ascii_case(b"2f")
                || (cfg!(windows) && escape.eq_ignore_ascii_case(b"5c"))
            {
                return None;
            }
        }
    }
    let directory = url.to_file_path().ok()?;
    directory.to_str()?;
    Some(directory)
}

#[derive(Clone)]
pub struct McpRoots {
    pub(crate) memory_scope: String,
    pub(crate) desktop: bool,
    cwd: PathBuf,
    startup: Option<PathBuf>,
    locked: Option<PathBuf>,
    workspaces: Vec<PathBuf>,
    client_roots: bool,
}

impl McpRoots {
    pub fn new(cwd: &Path, root: Option<&Path>, lock_root: bool) -> Result<Self> {
        let cwd = real_directory(cwd, &cwd.to_string_lossy())?;
        let startup = root
            .map(|path| real_directory(&cwd.join(path), &path.to_string_lossy()))
            .transpose()?;
        let locked = if lock_root {
            let base = startup
                .as_deref()
                .or_else(|| find_repo(&cwd))
                .unwrap_or(&cwd);
            Some(real_directory(
                base,
                &root.unwrap_or(base).to_string_lossy(),
            )?)
        } else {
            None
        };
        Ok(Self {
            memory_scope: if lock_root { "project" } else { "all" }.to_owned(),
            desktop: false,
            cwd,
            startup,
            locked,
            workspaces: Vec::new(),
            client_roots: false,
        })
    }

    fn check_lock(&self, directory: &Path, raw: &str) -> Result<()> {
        if let Some(locked) = &self.locked {
            ensure!(
                directory.starts_with(locked),
                "Root path escapes locked root: {raw}"
            );
        }
        Ok(())
    }

    fn select(
        &self,
        directory: &Path,
        raw: &str,
        explicit: bool,
        writing: bool,
    ) -> Result<RootSelection> {
        let real = real_directory(directory, raw)?;
        self.check_lock(&real, raw)?;
        let selected = select_root(&real, explicit, writing)?;
        self.check_lock(&selected.path, raw)?;
        Ok(selected)
    }

    fn candidates<'a>(&self, uris: impl Iterator<Item = &'a str>) -> Vec<PathBuf> {
        let mut candidates = Vec::new();
        for raw in uris {
            let Some(directory) = file_uri(raw) else {
                continue;
            };
            if directory.is_dir()
                && let Ok(root) = crate::repos::infer_rule_root(&directory, self.locked_root())
                && !candidates.contains(&root)
            {
                candidates.push(root);
            }
        }
        candidates
    }

    pub(super) fn initialize(&mut self, params: &Value) {
        if self.desktop {
            return;
        }
        self.client_roots = params["capabilities"]["roots"].is_object();
        self.workspaces = self.candidates(
            params["rootUri"].as_str().into_iter().chain(
                params["workspaceFolders"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|folder| folder["uri"].as_str()),
            ),
        );
    }

    pub(super) fn supports_roots(&self) -> bool {
        self.client_roots
    }

    pub(super) fn replace_roots(&mut self, roots: &Value) {
        if self.client_roots
            && let Some(roots) = roots.as_array()
        {
            self.workspaces = self.candidates(roots.iter().filter_map(|root| root["uri"].as_str()));
        }
    }

    pub(crate) fn locked_root(&self) -> Option<&Path> {
        self.locked.as_deref()
    }

    pub(crate) fn has_startup_root(&self) -> bool {
        self.startup.is_some()
    }

    pub(crate) fn workspace_refs(&self, selection: &Path) -> Vec<String> {
        self.workspaces
            .iter()
            .filter(|root| root.as_path() != selection)
            .map(|root| root.to_string_lossy().into_owned())
            .collect()
    }

    /// No alias registry exists without an anchor repository. Rebase all
    /// explicit path selectors to the original working directory so later
    /// selections cannot accidentally resolve relative to the first target.
    pub(crate) fn unrooted_repos(
        &self,
        explicit: &[String],
    ) -> Result<Option<(PathBuf, Vec<String>)>> {
        if explicit.is_empty()
            || self.startup.is_some()
            || !self.workspaces.is_empty()
            || find_repo(&self.cwd).is_some()
        {
            return Ok(None);
        }
        crate::repos::anchor_paths(&self.cwd, explicit, self.locked_root()).map(Some)
    }

    pub(super) fn for_call(
        &self,
        name: &str,
        raw: Option<&str>,
        paths: &[&str],
    ) -> Result<RootSelection> {
        self.for_linked_call(name, raw, paths, false)
    }

    pub(super) fn for_linked_call(
        &self,
        name: &str,
        raw: Option<&str>,
        paths: &[&str],
        linked: bool,
    ) -> Result<RootSelection> {
        let writing = matches!(
            name,
            "keel_task_create" | "keel_verify" | "keel_rules_add" | "keel_task_update"
        );
        if let Some(raw) = raw.filter(|raw| !trim(raw).is_empty()) {
            let requested = Path::new(trim(raw));
            if self.desktop && requested != Path::new(".") {
                ensure!(
                    requested.is_absolute()
                        && !requested
                            .components()
                            .any(|part| part == std::path::Component::ParentDir),
                    "Desktop uses the selected host repository; omit root instead of passing a guest path"
                );
                self.check_lock(requested, raw)?;
            }
            let directory = if requested.is_absolute() {
                requested.to_owned()
            } else {
                let base = self
                    .startup
                    .as_deref()
                    .or_else(|| self.workspaces.first().map(PathBuf::as_path))
                    .or_else(|| find_repo(&self.cwd))
                    .unwrap_or(&self.cwd);
                base.join(requested)
            };
            return self.select(&directory, raw, true, writing);
        }
        if let Some(startup) = &self.startup {
            // A startup root is an explicit operator choice, ahead of client workspace hints.
            return self.select(startup, &startup.to_string_lossy(), true, writing);
        }
        if let Some(path) = paths.iter().find(|value| Path::new(value).is_absolute()) {
            let selected = crate::repos::infer_rule_root(Path::new(path), self.locked_root())?;
            return Ok(RootSelection {
                path: selected,
                fallback: false,
            });
        }
        if writing && !(linked && name == "keel_verify") && self.workspaces.len() > 1 {
            let choices = self
                .workspaces
                .iter()
                .map(|path| crate::paths::display(path))
                .collect::<Vec<_>>()
                .join("; ");
            bail!(
                "Multiple workspace roots: {choices}. Pass \"root\" explicitly to choose where to write."
            );
        }
        if let Some(workspace) = self.workspaces.first() {
            let raw = workspace.to_string_lossy();
            let real = real_directory(workspace, &raw)?;
            self.check_lock(&real, &raw)?;
            // A cached workspace must still be its own repository, not a parent
            // selected after its marker was removed or its directory was replaced.
            ensure!(
                nearest_repo(&real) == Some(real.as_path()),
                "No repository marker at workspace root: {raw}. Refresh workspace roots or pass \"root\" explicitly."
            );
            return Ok(RootSelection {
                path: real,
                fallback: false,
            });
        }
        self.select(&self.cwd, &self.cwd.to_string_lossy(), false, writing)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::fs;
    use tempfile::tempdir;

    fn marker(path: &Path) {
        fs::create_dir_all(path.join(".keel")).unwrap();
        fs::write(path.join(".keel/config.yaml"), "version: 1").unwrap();
    }

    fn uri(path: &Path) -> String {
        Url::from_directory_path(path).unwrap().to_string()
    }

    #[test]
    fn recognizes_all_folders_and_refuses_ambiguous_writes() {
        let temp = tempdir().unwrap();
        let a = temp.path().join("space #文%25/a");
        let b = temp.path().join("b");
        marker(&a);
        marker(&b);
        let mut roots = McpRoots::new(temp.path(), None, false).unwrap();
        roots.initialize(&json!({
            "capabilities": {"roots":{"listChanged":true}},
            "rootUri": uri(&a),
            "workspaceFolders": [{"uri":uri(&a)},{"uri":uri(&b)}]
        }));
        assert!(roots.supports_roots());
        assert_eq!(
            roots.for_call("keel_rules_list", None, &[]).unwrap().path,
            canonicalize(&a).unwrap()
        );
        assert_eq!(
            roots
                .for_linked_call("keel_verify", None, &[], true)
                .unwrap()
                .path,
            canonicalize(&a).unwrap()
        );
        assert!(
            roots
                .for_linked_call("keel_task_create", None, &[], true)
                .is_err()
        );
        let message = roots
            .for_call("keel_verify", None, &[])
            .unwrap_err()
            .to_string();
        for path in [&a, &b] {
            assert!(message.contains(&crate::paths::display(&canonicalize(path).unwrap())));
        }
        roots.replace_roots(&json!([{"uri":uri(&b)}]));
        assert_eq!(
            roots.for_call("keel_verify", None, &[]).unwrap().path,
            canonicalize(&b).unwrap()
        );
    }

    #[test]
    fn invalid_or_unmarked_client_roots_do_not_authorize_writes() {
        let temp = tempdir().unwrap();
        let nested = temp.path().join("empty");
        fs::create_dir(&nested).unwrap();
        fs::create_dir(nested.join(".keel")).unwrap();
        let mut roots = McpRoots::new(&nested, None, false).unwrap();
        for value in [
            "https://example.invalid/test".to_owned(),
            format!("{}%zz", uri(&nested)),
            format!("{}%2F", uri(&nested)),
            uri(&nested),
        ] {
            roots.initialize(&json!({"rootUri":value}));
            assert!(roots.for_call("keel_verify", Some(" "), &[]).is_err());
            assert!(
                roots
                    .for_call("keel_rules_list", None, &[])
                    .unwrap()
                    .fallback
            );
        }
        assert!(roots.for_call("keel_verify", nested.to_str(), &[]).is_err());
    }

    #[test]
    fn absolute_paths_infer_a_primary_root_and_keep_lock_checks() {
        let temp = tempdir().unwrap();
        let a = temp.path().join("a");
        let b = temp.path().join("b");
        marker(&a);
        marker(&b);
        let ax = a.join("not-yet-created/file.rs");
        let bx = b.join("file.rs");
        let mut roots = McpRoots::new(temp.path(), None, false).unwrap();
        roots.initialize(&json!({"workspaceFolders":[{"uri":uri(&b)}]}));
        assert_eq!(
            roots
                .for_call("keel_rules_match", None, &[ax.to_str().unwrap()])
                .unwrap()
                .path,
            canonicalize(&a).unwrap()
        );
        assert_eq!(
            roots
                .for_call(
                    "keel_rules_match",
                    None,
                    &[ax.to_str().unwrap(), bx.to_str().unwrap()]
                )
                .unwrap()
                .path,
            canonicalize(&a).unwrap()
        );
        assert_eq!(
            roots.workspace_refs(&a),
            [canonicalize(&b).unwrap().to_string_lossy()]
        );
        let locked = McpRoots::new(temp.path(), Some(&a), true).unwrap();
        assert!(
            locked
                .for_call("keel_rules_match", b.to_str(), &[])
                .is_err()
        );
        let nested = a.join("nested");
        fs::create_dir(&nested).unwrap();
        let locked = McpRoots::new(temp.path(), Some(&nested), true).unwrap();
        assert!(locked.for_call("keel_rules_match", Some("."), &[]).is_err());
    }
}
