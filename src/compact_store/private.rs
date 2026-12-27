use crate::paths;
use anyhow::{Context, Result, ensure};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    path::{Component, Path, PathBuf},
    time::{Duration, Instant},
};
use tempfile::NamedTempFile;

#[cfg(unix)]
#[path = "unix.rs"]
mod platform;
#[cfg(windows)]
#[path = "windows.rs"]
mod platform;

const DENIED: &str = "Compact storage unavailable, unsafe or damaged";

pub(super) fn opaque_id() -> Result<String> {
    let mut bytes = [0; 16];
    platform::random(&mut bytes).map_err(|_| anyhow::anyhow!(DENIED))?;
    Ok(format!("{:032x}", u128::from_le_bytes(bytes)))
}

fn location() -> Result<PathBuf> {
    #[cfg(windows)]
    let base = std::env::var_os("LOCALAPPDATA").map(PathBuf::from);
    #[cfg(target_os = "macos")]
    let base = paths::home_dir().map(|home| home.join("Library/Application Support"));
    #[cfg(all(unix, not(target_os = "macos")))]
    let base = std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .or_else(|| paths::home_dir().map(|home| home.join(".local/state")));
    let base = base.context(DENIED)?;
    ensure!(
        base.is_absolute()
            && base.parent().is_some()
            && !base.components().any(|part| part == Component::ParentDir)
            && platform::local(&base),
        DENIED
    );
    Ok(base.join("keel-compact-v1"))
}

fn inspect(path: &Path, directory: bool) -> Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(meta) => {
            ensure!(
                !paths::linked_entry(&meta)
                    && if directory {
                        meta.is_dir()
                    } else {
                        meta.is_file()
                    },
                DENIED
            );
            Ok(true)
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error.into()),
    }
}

fn directory(root: &Path, create: bool) -> Result<Option<(PathBuf, File)>> {
    let path = location()?;
    for parent in path.ancestors().collect::<Vec<_>>().into_iter().rev() {
        if !inspect(parent, true)? {
            if !create {
                return Ok(None);
            }
            let base = parent.parent().context(DENIED)?;
            let target = paths::canonicalize(base)?.join(parent.file_name().context(DENIED)?);
            ensure!(!target.starts_with(root), DENIED);
            if let Err(error) = fs::create_dir(parent)
                && error.kind() != io::ErrorKind::AlreadyExists
            {
                return Err(error.into());
            }
            ensure!(inspect(parent, true)?, DENIED);
        }
        ensure!(
            !parent.join(".git").try_exists()? && !parent.join(".keel/config.yaml").try_exists()?,
            DENIED
        );
    }
    let path = paths::canonicalize(path)?;
    ensure!(!path.starts_with(root) && !root.starts_with(&path), DENIED);
    let directory = platform::open_dir(&path)?;
    platform::verify(&directory, true)?;
    Ok(Some((path, directory)))
}

fn checked_file(path: &Path, lock: bool, create: bool) -> Result<Option<File>> {
    if !inspect(path, false)? && !create {
        return Ok(None);
    }
    let mut options = OpenOptions::new();
    options.read(true).write(lock).create(create);
    platform::no_follow(&mut options);
    let file = options.open(path)?;
    platform::verify(&file, false)?;
    ensure!(
        file.metadata()?.is_file() && paths::canonicalize(path)? == path,
        DENIED
    );
    Ok(Some(file))
}

fn temporary(parent: &Path) -> Result<NamedTempFile> {
    let file = tempfile::Builder::new()
        .prefix(".compact-")
        .make_in(parent, |path| {
            OpenOptions::new()
                .read(true)
                .write(true)
                .create_new(true)
                .open(path)
        })?;
    platform::verify(file.as_file(), false)?;
    Ok(file)
}

#[derive(Debug)]
pub(super) struct Stage {
    pub file: NamedTempFile,
    _directory: File,
}

impl Stage {
    #[cfg(test)]
    pub(super) fn fixture() -> Self {
        let path = std::env::temp_dir();
        Self {
            file: temporary(&path).unwrap(),
            _directory: platform::open_dir(&path).unwrap(),
        }
    }

    pub(super) fn open(root: &Path) -> Result<Self> {
        let (path, guard) = directory(root, true)?.context(DENIED)?;
        Ok(Self {
            file: temporary(&path)?,
            _directory: guard,
        })
    }
}

pub(super) struct Locked {
    path: PathBuf,
    _directory: File,
    _lock: File,
}

impl Locked {
    pub(super) fn open(root: &Path, create: bool) -> Result<Option<Self>> {
        Self::acquire(root, create).map_err(|_| anyhow::anyhow!(DENIED))
    }

    fn acquire(root: &Path, create: bool) -> Result<Option<Self>> {
        let Some((directory, guard)) = directory(root, create)? else {
            return Ok(None);
        };
        let path = directory.join("ledger");
        let lock_path = directory.join("lock");
        let create_lock = create && !inspect(&lock_path, false)? && !inspect(&path, false)?;
        let Some(lock) = checked_file(&lock_path, true, create_lock)? else {
            ensure!(!inspect(&path, false)?, DENIED);
            return Ok(None);
        };
        ensure!(lock.metadata()?.len() == 0, DENIED);
        let start = Instant::now();
        loop {
            match lock.try_lock() {
                Ok(()) => break,
                Err(fs::TryLockError::WouldBlock) if start.elapsed() < Duration::from_secs(5) => {
                    std::thread::sleep(Duration::from_millis(5));
                }
                Err(_) => anyhow::bail!(DENIED),
            }
        }
        Ok(Some(Self {
            path,
            _directory: guard,
            _lock: lock,
        }))
    }

    pub(super) fn read(&self) -> Result<Option<Vec<u8>>> {
        self.load().map_err(|_| anyhow::anyhow!(DENIED))
    }

    pub(super) fn schedule(&self, destination: &str, create: bool) -> Result<File> {
        ensure!(super::ledger::hex(destination, 64), DENIED);
        let path = self.path.with_file_name(format!("auto-{destination}"));
        crate::context_client::settings::no_links(&path)?;
        platform::verify(&self._directory, true)?;
        let file = checked_file(&path, true, create)?.context(DENIED)?;
        ensure!(file.metadata()?.len() <= 512, DENIED);
        Ok(file)
    }

    fn load(&self) -> Result<Option<Vec<u8>>> {
        let Some(mut file) = checked_file(&self.path, false, false)? else {
            return Ok(None);
        };
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes)?;
        Ok(Some(bytes))
    }

    fn output_path(&self, id: &str) -> Result<PathBuf> {
        ensure!(super::ledger::hex(id, 32), DENIED);
        let parent = self.path.parent().context(DENIED)?;
        crate::context_client::settings::no_links(parent)?;
        ensure!(paths::canonicalize(parent)? == parent, DENIED);
        platform::verify(&self._directory, true)?;
        Ok(parent.join(format!("output-{id}.txt")))
    }

    pub(super) fn publish(&self, id: &str, stage: Stage, length: u64) -> Result<()> {
        let path = self.output_path(id)?;
        ensure!(stage.file.path().parent() == path.parent(), DENIED);
        ensure!(inspect(stage.file.path(), false)?, DENIED);
        platform::verify(stage.file.as_file(), false)?;
        ensure!(stage.file.as_file().metadata()?.len() == length, DENIED);
        stage.file.as_file().sync_all()?;
        stage.file.persist_noclobber(&path)?;
        Ok(())
    }

    pub(super) fn output(&self, id: &str, length: u64) -> Result<File> {
        let file = checked_file(&self.output_path(id)?, false, false)?.context(DENIED)?;
        ensure!(file.metadata()?.len() == length, DENIED);
        Ok(file)
    }

    pub(super) fn discard(&self, id: &str, payload: &super::ledger::Payload) -> Result<()> {
        let mut file = self.output(id, payload.bytes)?;
        let mut hash = Sha256::new();
        io::copy(&mut file, &mut hash)?;
        ensure!(format!("{:x}", hash.finalize()) == payload.sha256, DENIED);
        platform::verify(&file, false)?;
        drop(file);
        fs::remove_file(self.output_path(id)?)?;
        Ok(())
    }

    pub(super) fn cleanup_after_unlock(self, retired: Vec<(String, super::ledger::Payload)>) {
        if !retired.is_empty() && self._lock.unlock().is_ok() {
            for (id, payload) in retired {
                let _ = self.discard(&id, &payload);
            }
        }
    }

    pub(super) fn save(&self, bytes: &[u8]) -> Result<()> {
        self.replace(bytes).map_err(|_| anyhow::anyhow!(DENIED))
    }

    fn replace(&self, bytes: &[u8]) -> Result<()> {
        let parent = self.path.parent().context(DENIED)?;
        crate::context_client::settings::no_links(parent)?;
        ensure!(paths::canonicalize(parent)? == parent, DENIED);
        platform::verify(&self._directory, true)?;
        let replace = checked_file(&self.path, false, false)?.is_some();
        let mut temp = temporary(parent)?;
        temp.write_all(bytes)?;
        temp.as_file().sync_all()?;
        platform::verify(temp.as_file(), false)?;
        if replace {
            temp.persist(&self.path)?;
        } else {
            temp.persist_noclobber(&self.path)?;
        }
        #[cfg(unix)]
        self._directory.sync_all()?;
        Ok(())
    }
}
