use super::{Client, check_cancel, hash, load_state, settings, state_path, sync_lock, workspace};
use crate::{git, paths};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::HashSet,
    fs, io,
    path::{Component, Path, PathBuf},
};

#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Volume {
    root: PathBuf,
    device: u64,
}

impl Volume {
    pub(super) fn capture(path: &Path) -> Option<Self> {
        let mut root = paths::canonicalize(path).ok()?;
        let device = device(&fs::metadata(&root).ok()?);
        #[cfg(unix)]
        while let Some(parent) = root.parent() {
            if device != self::device(&fs::metadata(parent).ok()?) {
                break;
            }
            root = parent.to_owned();
        }
        #[cfg(windows)]
        {
            root = drive_root(&root)?;
        }
        Some(Self { root, device })
    }

    fn available(&self, path: &Path) -> bool {
        path.starts_with(&self.root)
            && settings::no_links(&self.root).is_ok()
            && fs::metadata(&self.root)
                .is_ok_and(|meta| meta.is_dir() && device(&meta) == self.device)
            && path
                .ancestors()
                .find_map(|parent| fs::metadata(parent).ok())
                .is_some_and(|meta| device(&meta) == self.device)
    }
}

fn device(meta: &fs::Metadata) -> u64 {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        meta.dev()
    }
    #[cfg(not(unix))]
    {
        let _ = meta;
        0
    }
}

#[cfg(windows)]
fn drive_root(path: &Path) -> Option<PathBuf> {
    let mut parts = path.components();
    match (parts.next(), parts.next()) {
        (Some(Component::Prefix(prefix)), Some(Component::RootDir))
            if matches!(prefix.kind(), std::path::Prefix::Disk(_)) =>
        {
            Some(PathBuf::from(format!(
                "{}\\",
                prefix.as_os_str().to_string_lossy()
            )))
        }
        _ => None,
    }
}

fn valid_key(key: &str) -> bool {
    key.len() == 64
        && key
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RemoteWorkspace {
    workspace_key: String,
    root_path: String,
    is_worktree: bool,
    #[serde(default)]
    common_root_hash: Option<String>,
}

pub(super) fn registered_roots(client: &Client<'_>) -> Result<Vec<(String, String)>> {
    Ok(list(client, "")?
        .into_iter()
        .map(|item| (item.workspace_key, item.root_path))
        .collect())
}

fn list(client: &Client<'_>, suffix: &str) -> Result<Vec<RemoteWorkspace>> {
    let result = client.request("GET", &format!("/v1/workspaces{suffix}"), None, false)?;
    ensure!(
        result.get("hasMore") != Some(&json!(true))
            && result.get("nextCursor").is_none_or(Value::is_null),
        "Workspace listing is incomplete; refusing prune"
    );
    let rows = if result.is_array() {
        &result
    } else {
        result
            .get("workspaces")
            .or_else(|| result.get("items"))
            .context("Invalid workspace listing; refusing prune")?
    };
    let workspaces: Vec<RemoteWorkspace> = serde_json::from_value(rows.clone())
        .map_err(|_| anyhow::anyhow!("Invalid workspace listing; refusing prune"))?;
    let mut keys = HashSet::new();
    for item in &workspaces {
        ensure!(
            valid_key(&item.workspace_key) && keys.insert(&item.workspace_key),
            "Invalid or duplicate workspace key; refusing prune"
        );
    }
    if let Some(total) = result.get("total").and_then(Value::as_u64) {
        ensure!(
            total == workspaces.len() as u64,
            "Workspace listing is incomplete; refusing prune"
        );
    }
    Ok(workspaces)
}

fn cache_file(directory: &Path, key: &str) -> Result<PathBuf> {
    ensure!(valid_key(key), "Invalid cache key");
    let path = directory.join(format!("{key}.json"));
    settings::no_links(&path)?;
    match fs::symlink_metadata(&path) {
        Ok(meta) => ensure!(meta.is_file(), "Context cache entry is not a regular file"),
        Err(error) if error.kind() == io::ErrorKind::NotFound => (),
        Err(error) => return Err(error.into()),
    }
    Ok(path)
}

fn remove_cache(directory: &Path, key: &str, dry_run: bool) -> Result<bool> {
    let path = cache_file(directory, key)?;
    if !path.try_exists()? {
        return Ok(false);
    }
    if !dry_run {
        settings::no_links(&path)?;
        match fs::remove_file(&path) {
            Ok(()) => (),
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
            Err(error) => return Err(error.into()),
        }
    }
    Ok(true)
}

enum Presence {
    Present,
    Missing,
    Uncertain,
}

fn presence(item: &RemoteWorkspace, current: &Path, cache: &Path) -> Presence {
    let path = Path::new(&item.root_path);
    if !path.is_absolute()
        || path
            .components()
            .any(|part| matches!(part, Component::ParentDir | Component::CurDir))
        || hash(paths::display(path).as_bytes()) != item.workspace_key
        || settings::no_links(path).is_err()
    {
        return Presence::Uncertain;
    }
    match fs::metadata(path) {
        Ok(meta) if meta.is_dir() && paths::nearest_repo(path) == Some(path) => {
            return Presence::Present;
        }
        Err(error) if error.kind() != io::ErrorKind::NotFound => return Presence::Uncertain,
        _ => (),
    }
    let state = load_state(cache);
    let known_volume = state.root_path.as_deref() == Some(item.root_path.as_str());
    if known_volume && let Some(volume) = state.volume {
        return if volume.available(path) {
            Presence::Missing
        } else {
            Presence::Uncertain
        };
    }
    #[cfg(windows)]
    {
        if drive_root(path).is_some_and(|drive| drive.is_dir()) {
            return Presence::Missing;
        }
    }
    #[cfg(unix)]
    {
        if let Some(parent) = path.parent()
            && parent.is_dir()
            && current.starts_with(parent)
            && let (Ok(parent_meta), Ok(current_meta)) =
                (fs::metadata(parent), fs::metadata(current))
            && device(&parent_meta) == device(&current_meta)
        {
            return Presence::Missing;
        }
    }
    let _ = current;
    Presence::Uncertain
}

pub(super) fn auto_prune(
    root: &Path,
    key: &str,
    client: &Client<'_>,
    identity: &git::WorktreeIdentity,
    report: &mut Value,
) {
    let Some(common) = identity
        .common_root_hash
        .as_ref()
        .filter(|_| !identity.is_worktree)
    else {
        return;
    };
    let live = git::worktree_roots(root);
    if live.is_empty() || !live.iter().any(|path| path == root) {
        return;
    }
    let result = (|| -> Result<()> {
        let cache = state_path(root, key, client)?;
        let directory = cache.parent().context("Invalid cache directory")?;
        let live_keys = live
            .iter()
            .map(|path| hash(paths::display(path).as_bytes()))
            .collect::<HashSet<_>>();
        let workspaces = list(
            client,
            &format!("?commonRootHash={common}&worktreesOnly=true"),
        )?;
        let mut pruned = Vec::new();
        for item in workspaces {
            check_cancel(client.cancel)?;
            if !item.is_worktree
                || item.workspace_key == key
                || live_keys.contains(&item.workspace_key)
                || item.common_root_hash.as_deref() != Some(common)
            {
                continue;
            }
            let cache = cache_file(directory, &item.workspace_key)?;
            if !matches!(presence(&item, root, &cache), Presence::Missing) {
                continue;
            }
            let refreshed = git::worktree_roots(root);
            if !refreshed.iter().any(|path| path == root) {
                break;
            }
            if refreshed
                .iter()
                .any(|path| hash(paths::display(path).as_bytes()) == item.workspace_key)
            {
                continue;
            }
            client.request(
                "DELETE",
                &format!("/v1/workspaces/{}", item.workspace_key),
                None,
                false,
            )?;
            pruned.push(item.workspace_key.clone());
            report["prunedWorktrees"] = json!(pruned);
            remove_cache(directory, &item.workspace_key, false)?;
        }
        Ok(())
    })();
    if let Err(error) = result {
        report["pruneWarning"] = json!(format!(
            "Automatic worktree cleanup skipped or incomplete: {error}"
        ));
    }
}

pub(crate) fn prune(root: &Path, dry_run: bool, all_missing: bool) -> Result<Value> {
    let (root, current_key) = workspace(root)?;
    let lock = sync_lock(&root);
    let _guard = lock
        .try_lock()
        .map_err(|_| anyhow::anyhow!("Remote context sync already in progress"))?;
    let client = Client::new(&root)?;
    let current_cache = state_path(&root, &current_key, &client)?;
    let directory = current_cache.parent().context("Invalid cache directory")?;
    let workspaces = list(&client, "")?;
    let mut remaining = workspaces
        .iter()
        .map(|item| item.workspace_key.clone())
        .collect::<HashSet<_>>();
    let mut report = json!({"dryRun":dry_run,"prunedWorkspaces":[],"prunedLocalCaches":[],"skippedUnmounted":[],"warnings":[]});
    for item in &workspaces {
        if item.workspace_key == current_key || (!item.is_worktree && !all_missing) {
            continue;
        }
        let attempt = (|| -> Result<()> {
            let cache = cache_file(directory, &item.workspace_key)?;
            match presence(item, &root, &cache) {
                Presence::Present => return Ok(()),
                Presence::Uncertain => {
                    report["skippedUnmounted"].as_array_mut().unwrap().push(json!({"workspaceKey":item.workspace_key,"rootPath":item.root_path,"reason":"volume unavailable or path ownership uncertain"}));
                    return Ok(());
                }
                Presence::Missing => (),
            }
            if !dry_run {
                client.request(
                    "DELETE",
                    &format!("/v1/workspaces/{}", item.workspace_key),
                    None,
                    false,
                )?;
            }
            report["prunedWorkspaces"]
                .as_array_mut()
                .unwrap()
                .push(json!(item.workspace_key));
            remaining.remove(&item.workspace_key);
            Ok(())
        })();
        if let Err(error) = attempt {
            report["warnings"]
                .as_array_mut()
                .unwrap()
                .push(json!(format!(
                    "Workspace {} retained: {error}",
                    item.workspace_key
                )));
        }
    }
    match fs::read_dir(directory) {
        Ok(entries) => {
            for entry in entries {
                let entry = entry?;
                let path = entry.path();
                if path.extension().is_none_or(|extension| extension != "json") {
                    continue;
                }
                let Some(key) = path.file_stem().and_then(|name| name.to_str()) else {
                    continue;
                };
                if !valid_key(key) || key == current_key || remaining.contains(key) {
                    continue;
                }
                match remove_cache(directory, key, dry_run) {
                    Ok(true) => report["prunedLocalCaches"]
                        .as_array_mut()
                        .unwrap()
                        .push(json!(key)),
                    Ok(false) => (),
                    Err(error) => report["warnings"]
                        .as_array_mut()
                        .unwrap()
                        .push(json!(format!("Cache {key} retained: {error}"))),
                }
            }
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => (),
        Err(error) => return Err(error.into()),
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cached_volume_must_still_exist_and_match_device() {
        let temp = tempfile::tempdir().unwrap();
        let root = paths::canonicalize(temp.path()).unwrap();
        let volume = Volume::capture(&root).unwrap();
        assert!(volume.available(&root.join("missing")));
        let mut changed = volume.clone();
        changed.device = changed.device.wrapping_add(1);
        assert!(!changed.available(&root.join("missing")));
        changed.root = root.join("offline");
        changed.device = volume.device;
        assert!(!changed.available(&changed.root.join("missing")));
    }

    #[test]
    fn malformed_keys_never_form_cache_paths() {
        let temp = tempfile::tempdir().unwrap();
        for key in ["../escape", "short", "", &"A".repeat(64)] {
            assert!(cache_file(temp.path(), key).is_err());
        }
        assert!(cache_file(temp.path(), &"a".repeat(64)).is_ok());
    }

    #[cfg(unix)]
    #[test]
    fn unknown_unix_volume_is_not_assumed_mounted() {
        let temp = tempfile::tempdir().unwrap();
        let base = paths::canonicalize(temp.path()).unwrap();
        let current = base.join("main");
        let offline = base.join("volume");
        fs::create_dir(&current).unwrap();
        fs::create_dir(&offline).unwrap();
        let missing = offline.join("repo");
        let root_path = paths::display(&missing);
        let item = RemoteWorkspace {
            workspace_key: hash(root_path.as_bytes()),
            root_path,
            is_worktree: true,
            common_root_hash: None,
        };
        assert!(matches!(
            presence(&item, &current, &base.join("absent-cache.json")),
            Presence::Uncertain
        ));
    }
}
