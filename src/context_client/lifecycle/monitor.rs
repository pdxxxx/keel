use super::{
    Client, check_cancel, git, hash, list, missing_worktree, paths, remove_cache, remove_worktree,
    settings, state_path, sync_lock, valid_key, workspace,
};
use anyhow::{Context, Result, ensure};
use notify::{EventKind, RecursiveMode, Watcher};
use std::{
    path::{Path, PathBuf},
    sync::{atomic::AtomicBool, mpsc},
    thread,
    time::{Duration, Instant},
};

const GRACE: Duration = Duration::from_secs(3);
const RESCAN: Duration = Duration::from_secs(15);
const REFRESH: Duration = Duration::from_secs(300);
const TICK: Duration = Duration::from_millis(100);

struct Monitor<'a> {
    root: &'a Path,
    foreground: bool,
    client: Client<'a>,
    cache: PathBuf,
    common: String,
}

impl Monitor<'_> {
    fn enabled(&self) -> bool {
        if check_cancel(self.client.cancel).is_err() {
            return false;
        }
        let Ok(current) = settings::load(self.root) else {
            return false;
        };
        if current.explicitly_disabled || (!self.foreground && !current.watch) {
            return false;
        }
        let pinned = &self.client.settings;
        (current.enabled && current.url == pinned.url && current.key == pinned.key)
            || (pinned.config_source.local_credentials()
                && matches!(self.root.try_exists(), Ok(false))
                && current.url.is_empty()
                && current.key.is_empty())
    }

    fn registry(&self, main: &Path) -> Result<git::WorktreeRegistry> {
        settings::no_links(&main.join(".git"))?;
        let live = git::worktree_registry(main).context("Cannot verify Git worktrees")?;
        ensure!(
            live.main == main
                && hash(paths::display(&live.common).as_bytes()) == self.common
                && (!self.root.try_exists()? || live.registered.contains(self.root)),
            "Git worktree family changed"
        );
        settings::no_links(&live.common.join("worktrees"))?;
        Ok(live)
    }

    fn sweep(&self, live: &git::WorktreeRegistry) -> Result<()> {
        let items = list(
            &self.client,
            &format!("?commonRootHash={}&worktreesOnly=true", self.common),
        )?;
        let mut candidates = Vec::new();
        for item in items {
            if item.prune_revision.as_deref().is_some_and(valid_key)
                && missing_worktree(&item, live, &self.common, &self.cache).unwrap_or(false)
            {
                candidates.push(item);
            }
        }
        if candidates.is_empty() {
            return Ok(());
        }
        let start = Instant::now();
        while start.elapsed() < GRACE {
            check_cancel(self.client.cancel)?;
            thread::sleep(TICK);
        }
        let mut retry = false;
        for item in candidates {
            check_cancel(self.client.cancel)?;
            let target = Path::new(&item.root_path);
            let lock = sync_lock(target);
            let Ok(_guard) = lock.try_lock() else {
                retry = true;
                continue;
            };
            let refreshed = self.registry(&live.main)?;
            if !missing_worktree(&item, &refreshed, &self.common, &self.cache)? {
                continue;
            }
            ensure!(self.enabled(), "Worktree monitor stopped");
            if remove_worktree(&self.client, &item, &self.common).is_err() {
                retry = true;
                continue;
            }
            if matches!(target.try_exists(), Ok(false)) {
                remove_cache(&self.cache, &item.workspace_key, false)?;
            }
        }
        ensure!(!retry, "Worktree cleanup deferred");
        Ok(())
    }

    fn watch(&self, initial: git::WorktreeRegistry) {
        let main = initial.main;
        let metadata = initial.common.join("worktrees");
        let watched = metadata.clone();
        let (events, received) = mpsc::sync_channel(1);
        let mut watcher =
            notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
                if event.as_ref().map_or(true, |event| {
                    event.need_rescan()
                        || (!matches!(event.kind, EventKind::Access(_))
                            && event.paths.iter().any(|path| path.starts_with(&watched)))
                }) {
                    let _ = events.try_send(());
                }
            })
            .ok();
        if let Some(watcher) = &mut watcher {
            let _ = watcher.watch(&initial.common, RecursiveMode::NonRecursive);
        }
        let mut attached = false;
        let mut previous = None;
        let mut next = Instant::now();
        let mut refresh = next;
        let mut backoff = GRACE;
        while check_cancel(self.client.cancel).is_ok() {
            if Instant::now() < next {
                thread::sleep(TICK);
                if received.try_recv().is_ok() && previous.is_some() {
                    next = next.min(Instant::now() + Duration::from_millis(300));
                }
                continue;
            }
            if !self.enabled() {
                break;
            }
            if settings::no_links(&metadata).is_err() || !metadata.is_dir() {
                attached = false;
            } else if !attached && let Some(watcher) = &mut watcher {
                attached = watcher
                    .watch(&metadata, RecursiveMode::NonRecursive)
                    .is_ok();
            }
            next = Instant::now() + RESCAN;
            let Ok(live) = self.registry(&main) else {
                previous = None;
                continue;
            };
            if previous.as_ref() != Some(&live) || Instant::now() >= refresh {
                if self.sweep(&live).is_err() {
                    previous = None;
                    next = Instant::now() + backoff;
                    backoff = (backoff * 2).min(REFRESH);
                    continue;
                }
                backoff = GRACE;
                refresh = Instant::now() + REFRESH;
                previous = Some(live);
            }
        }
    }
}

pub(in crate::context_client) fn run(root: &Path, foreground: bool, cancel: &AtomicBool) {
    let Ok((root, key)) = workspace(root) else {
        return;
    };
    let Ok(client) = Client::with_budget(&root, Some(cancel), Some(3000)) else {
        return;
    };
    if (!foreground && !client.settings.watch) || settings::no_links(&root.join(".git")).is_err() {
        return;
    }
    let Some(initial) = git::worktree_registry(&root) else {
        return;
    };
    if settings::no_links(&initial.common).is_err() || workspace(&initial.main).is_err() {
        return;
    }
    let Ok(mut cache) = state_path(&root, &key, &client) else {
        return;
    };
    cache.pop();
    let common = hash(paths::display(&initial.common).as_bytes());
    let lock = sync_lock(&cache.join(format!("worktree-{common}")));
    let monitor = Monitor {
        root: &root,
        foreground,
        client,
        cache,
        common,
    };
    while check_cancel(Some(cancel)).is_ok() {
        if let Ok(_owner) = lock.try_lock() {
            monitor.watch(initial);
            break;
        }
        thread::sleep(TICK);
    }
}
