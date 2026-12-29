use super::{lifecycle, settings, sync_until, workspace};
use anyhow::Result;
use notify::{RecursiveMode, Watcher};
use std::{
    collections::{BTreeSet, HashMap, VecDeque},
    path::{Path, PathBuf},
    sync::{LazyLock, Mutex, mpsc},
    thread,
    time::{Duration, Instant},
};

pub(crate) struct Watch {
    stop: mpsc::Sender<()>,
    cancelled: std::sync::Arc<std::sync::atomic::AtomicBool>,
    job: Option<thread::JoinHandle<()>>,
    lifecycle: Option<thread::JoinHandle<()>>,
}

const MAX_WATCHERS: usize = 8;
const MAX_DIRTY: usize = 4096;
static DIRTY: LazyLock<Mutex<HashMap<PathBuf, Changes>>> = LazyLock::new(Mutex::default);

#[derive(Clone, Default)]
pub(super) struct Changes {
    paths: BTreeSet<PathBuf>,
    rescan: bool,
    generation: u64,
}

impl Changes {
    pub(super) fn at(root: &Path) -> Self {
        DIRTY
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .get(root)
            .cloned()
            .unwrap_or_default()
    }

    pub(super) fn affects(&self, path: &Path) -> bool {
        self.rescan || self.paths.contains(path)
    }

    fn record(root: &Path, event: &notify::Result<notify::Event>) {
        let mut roots = DIRTY.lock().unwrap_or_else(|error| error.into_inner());
        let changes = roots.entry(root.to_owned()).or_default();
        changes.generation = changes.generation.wrapping_add(1);
        if let Ok(event) = event
            && !event.need_rescan()
            && changes.paths.len() + event.paths.len() <= MAX_DIRTY
        {
            changes.paths.extend(
                event
                    .paths
                    .iter()
                    .filter(|path| path.starts_with(root))
                    .cloned(),
            );
        } else {
            changes.rescan = true;
        }
    }

    pub(super) fn acknowledge(&self, root: &Path) {
        let mut roots = DIRTY.lock().unwrap_or_else(|error| error.into_inner());
        if let Some(current) = roots.get_mut(root)
            && self.generation == current.generation
        {
            current.paths.clear();
            current.rescan = false;
        }
    }
}

#[derive(Default)]
pub(crate) struct WatchPool {
    active: VecDeque<(PathBuf, Watch)>,
    retired: Vec<Watch>,
    pending: VecDeque<(PathBuf, bool)>,
}

impl WatchPool {
    pub(crate) fn touch(&mut self, root: &Path, locked: Option<&Path>) {
        let Ok((root, _)) = workspace(root) else {
            return;
        };
        if locked.is_some_and(|locked| !root.starts_with(locked)) {
            return;
        }
        if let Some(index) = self.active.iter().position(|(path, _)| path == &root) {
            let entry = self.active.remove(index).unwrap();
            self.active.push_back(entry);
            return;
        }
        self.pending.retain(|(path, _)| path != &root);
        self.pending.push_back((root, locked.is_none()));
        if self.pending.len() > MAX_WATCHERS {
            self.pending.pop_front();
        }
        self.reap();
    }

    pub(crate) fn reap(&mut self) {
        self.retired.retain(|watch| !watch.finished());
        while self.retired.len() < MAX_WATCHERS {
            let Some((root, monitor_family)) = self.pending.pop_front() else {
                break;
            };
            let Ok(watch) = Watch::start_with(&root, false, monitor_family) else {
                continue;
            };
            if self.active.len() == MAX_WATCHERS {
                let (_, oldest) = self.active.pop_front().unwrap();
                oldest.stop();
                self.retired.push(oldest);
            }
            self.active.push_back((root, watch));
        }
    }

    pub(crate) fn stop(&self) {
        for watch in self
            .active
            .iter()
            .map(|(_, watch)| watch)
            .chain(self.retired.iter())
        {
            watch.stop();
        }
    }
}

impl Drop for WatchPool {
    fn drop(&mut self) {
        self.stop();
    }
}

impl Watch {
    fn start_with(root: &Path, foreground: bool, monitor_family: bool) -> Result<Self> {
        let root = root.to_owned();
        let (stop, stopped) = mpsc::channel();
        let cancelled = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let worker_cancel = cancelled.clone();
        let monitor_root = root.clone();
        let job = thread::Builder::new()
            .name("keel-context-watch".into())
            .spawn(move || {
                let Ok(config) = settings::load(&root) else {
                    return;
                };
                if !config.enabled || (!foreground && !config.watch) || workspace(&root).is_err() {
                    return;
                }
                let (events, received) = mpsc::sync_channel(1);
                let observed = root.clone();
                let worktree_metadata = root.join(".git/worktrees");
                let Ok(mut watcher) =
                    notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
                        if event.as_ref().map_or(true, |event| {
                            if !event.need_rescan()
                                && !event.paths.is_empty()
                                && event
                                    .paths
                                    .iter()
                                    .all(|path| path.starts_with(&worktree_metadata))
                            {
                                return false;
                            }
                            event.need_rescan()
                                || matches!(
                                    event.kind,
                                    notify::EventKind::Create(_)
                                        | notify::EventKind::Modify(_)
                                        | notify::EventKind::Remove(_)
                                )
                        }) {
                            Changes::record(&observed, &event);
                            let _ = events.try_send(());
                        }
                    })
                else {
                    return;
                };
                if watcher.watch(&root, RecursiveMode::Recursive).is_err() {
                    return;
                }
                if config.sync_mem == settings::SyncMem::Project {
                    for directory in crate::mem::sync_watch_dirs(&root).unwrap_or_default() {
                        if settings::no_links(&directory).is_ok() {
                            let _ = watcher.watch(&directory, RecursiveMode::Recursive);
                        }
                    }
                }
                let mut changed = Some(Instant::now());
                let mut last = Instant::now();
                loop {
                    match stopped.recv_timeout(Duration::from_millis(50)) {
                        Ok(()) | Err(mpsc::RecvTimeoutError::Disconnected) => break,
                        Err(mpsc::RecvTimeoutError::Timeout) => (),
                    }
                    if received.try_recv().is_ok() {
                        changed = Some(Instant::now());
                    }
                    if changed.is_some_and(|time| {
                        time.elapsed() >= Duration::from_millis(200)
                            || last.elapsed() >= Duration::from_secs(3)
                    }) || last.elapsed() >= Duration::from_secs(30)
                    {
                        if settings::load(&root).is_ok_and(|current| {
                            !current.enabled || (!foreground && !current.watch)
                        }) {
                            break;
                        }
                        if root.is_dir()
                            && let Err(error) =
                                sync_until(&root, false, false, Some(&worker_cancel), None, false)
                        {
                            eprintln!("keel context watch: {error}");
                        }
                        changed = None;
                        last = Instant::now();
                    }
                }
                drop(watcher);
                DIRTY
                    .lock()
                    .unwrap_or_else(|error| error.into_inner())
                    .remove(&root);
            })?;
        let lifecycle = if monitor_family {
            let flag = cancelled.clone();
            thread::Builder::new()
                .name("keel-worktree-watch".into())
                .spawn(move || lifecycle::monitor(&monitor_root, foreground, &flag))
                .ok()
        } else {
            None
        };
        Ok(Self {
            stop,
            cancelled,
            job: Some(job),
            lifecycle,
        })
    }

    pub(crate) fn foreground(root: &Path) -> Result<()> {
        workspace(root)?;
        anyhow::ensure!(
            settings::load(root)?.enabled,
            "Remote context is not configured"
        );
        let _interrupt = crate::verify::install_interrupt_handler()?;
        let _watch = Self::start_with(root, true, true)?;
        loop {
            crate::verify::check_interrupted()?;
            thread::sleep(Duration::from_millis(100));
        }
    }

    pub(crate) fn stop(&self) {
        self.cancelled
            .store(true, std::sync::atomic::Ordering::Relaxed);
        let _ = self.stop.send(());
    }

    pub(crate) fn finished(&self) -> bool {
        self.job.as_ref().is_none_or(|job| job.is_finished())
            && self.lifecycle.as_ref().is_none_or(|job| job.is_finished())
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        self.stop();
        if let Some(job) = self.job.take() {
            let _ = job.join();
        }
        if let Some(job) = self.lifecycle.take() {
            let _ = job.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn watch_pool_refreshes_lru_and_rejects_unmarked_or_locked_out_roots() {
        let temp = tempfile::tempdir().unwrap();
        let mut roots = Vec::new();
        for index in 0..9 {
            let root = temp.path().join(format!("repo-{index}"));
            std::fs::create_dir_all(root.join(".keel")).unwrap();
            std::fs::write(root.join(".keel/config.yaml"), "version: 1\n").unwrap();
            std::fs::write(
                root.join(".keel/config.local.yaml"),
                "context: {enabled: false}\n",
            )
            .unwrap();
            roots.push(crate::paths::canonicalize(root).unwrap());
        }
        let mut pool = WatchPool::default();
        pool.touch(temp.path(), None);
        pool.touch(&roots[1], Some(&roots[0]));
        assert!(pool.active.is_empty());
        for root in &roots[..8] {
            pool.touch(root, None);
        }
        assert_eq!(pool.active.len(), MAX_WATCHERS);
        pool.touch(&roots[0], None);
        pool.touch(&roots[8], None);
        assert_eq!(pool.active.len(), MAX_WATCHERS);
        assert!(!pool.active.iter().any(|(root, _)| root == &roots[1]));
        assert_eq!(pool.active.front().unwrap().0, roots[2]);
        assert_eq!(pool.active.back().unwrap().0, roots[8]);
        assert!(pool.active.iter().any(|(root, _)| root == &roots[0]));
        pool.stop();
        assert!(
            pool.active
                .iter()
                .all(|(_, watch)| watch.cancelled.load(std::sync::atomic::Ordering::Relaxed))
        );
        assert!(
            pool.retired
                .iter()
                .all(|watch| watch.cancelled.load(std::sync::atomic::Ordering::Relaxed))
        );
    }
}
