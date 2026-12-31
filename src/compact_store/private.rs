use super::ledger::{CACHE_BYTES, Ledger, Payload};
use crate::paths;
use anyhow::{Context, Result, ensure};
use flate2::{Compression, read::ZlibDecoder, write::ZlibEncoder};
use rusqlite::{Connection, OpenFlags, params};
use sha2::{Digest, Sha256};
use std::cell::OnceCell;
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Seek},
    path::{Component, Path, PathBuf},
    time::{Duration, Instant},
};
use tempfile::{NamedTempFile, SpooledTempFile, spooled_tempfile_in};

const MEMORY_BUFFER: usize = 256 * 1024;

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
    pub file: SpooledTempFile,
    _directory: File,
}

impl Stage {
    #[cfg(test)]
    pub(super) fn fixture() -> Self {
        let path = std::env::temp_dir();
        Self {
            file: spooled_tempfile_in(MEMORY_BUFFER, &path),
            _directory: platform::open_dir(&path).unwrap(),
        }
    }

    pub(super) fn open(root: &Path) -> Result<Self> {
        let (path, guard) = directory(root, true)?.context(DENIED)?;
        Ok(Self {
            file: spooled_tempfile_in(MEMORY_BUFFER, &path),
            _directory: guard,
        })
    }
}

pub(super) struct Locked {
    db: OnceCell<Connection>,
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
        // Several processes can queue behind separate durable commits. Bound
        // the whole queue wait independently of the SQLite transaction time.
        let start = Instant::now();
        loop {
            match lock.try_lock() {
                Ok(()) => break,
                Err(fs::TryLockError::WouldBlock) if start.elapsed() < Duration::from_secs(20) => {
                    std::thread::sleep(Duration::from_millis(5));
                }
                Err(_) => anyhow::bail!(DENIED),
            }
        }
        Ok(Some(Self {
            db: OnceCell::new(),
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
        let mut header = [0; 16];
        if file.read_exact(&mut header).is_ok() && &header == b"SQLite format 3\0" {
            let db = database(&self.path)?;
            ensure!(
                db.pragma_query_value(None, "application_id", |row| row.get::<_, i64>(0))?
                    == APP_ID,
                DENIED
            );
            let bytes =
                db.query_row("SELECT snapshot FROM state WHERE id = 1", [], |r| r.get(0))?;
            self.db.set(db).map_err(|_| anyhow::anyhow!(DENIED))?;
            return Ok(Some(bytes));
        }
        file.rewind()?;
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

    fn legacy(&self, id: &str, length: u64) -> Result<File> {
        let file = checked_file(&self.output_path(id)?, false, false)?.context(DENIED)?;
        ensure!(file.metadata()?.len() == length, DENIED);
        Ok(file)
    }

    fn discard(&self, id: &str, payload: &super::ledger::Payload) -> Result<()> {
        let mut file = self.legacy(id, payload.bytes)?;
        let mut hash = Sha256::new();
        io::copy(&mut file, &mut hash)?;
        ensure!(format!("{:x}", hash.finalize()) == payload.sha256, DENIED);
        platform::verify(&file, false)?;
        drop(file);
        fs::remove_file(self.output_path(id)?)?;
        Ok(())
    }

    // Listing needs only the index. Check every retained ID with one query
    // and never read a compressed body until the user requests recovery.
    pub(super) fn filter_missing(&self, ledger: &mut Ledger) -> Result<()> {
        if let Some(db) = self.db.get() {
            let mut query = db.prepare("SELECT id, raw_bytes FROM outputs")?;
            let sizes = query
                .query_map([], |row| {
                    Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
                })?
                .collect::<rusqlite::Result<std::collections::HashMap<_, _>>>()?;
            ledger.entries.retain(|entry| {
                entry
                    .payload
                    .as_ref()
                    .is_some_and(|p| sizes.get(&entry.id).copied() == Some(p.bytes as i64))
            });
        } else {
            ledger.entries.retain(|entry| {
                entry
                    .payload
                    .as_ref()
                    .is_none_or(|p| self.legacy(&entry.id, p.bytes).is_ok())
            });
        }
        Ok(())
    }

    pub(super) fn contains(&self, id: &str, length: u64) -> bool {
        match self.db.get() {
            Some(db) => db
                .query_row(
                    "SELECT 1 FROM outputs WHERE id = ?1 AND raw_bytes = ?2",
                    params![id, length as i64],
                    |_| Ok(()),
                )
                .is_ok(),
            None => self.legacy(id, length).is_ok(),
        }
    }

    pub(super) fn output(&self, id: &str, length: u64) -> Result<SpooledTempFile> {
        let mut file = spooled_tempfile_in(MEMORY_BUFFER, self.path.parent().context(DENIED)?);
        let Some(db) = self.db.get() else {
            io::copy(&mut self.legacy(id, length)?, &mut file)?;
            file.rewind()?;
            return Ok(file);
        };
        ensure!(length <= CACHE_BYTES, DENIED);
        let row = db.query_row(
            "SELECT rowid FROM outputs WHERE id = ?1 AND raw_bytes = ?2",
            params![id, length as i64],
            |r| r.get(0),
        )?;
        let blob = db.blob_open("main", "outputs", "zlib", row, true)?;
        let compressed = blob.len() as u64;
        let mut decoder = ZlibDecoder::new(blob);
        let written = io::copy(&mut decoder.by_ref().take(length + 1), &mut file)?;
        ensure!(
            written == length && decoder.total_in() == compressed,
            DENIED
        );
        file.rewind()?;
        Ok(file)
    }

    pub(super) fn save(
        &self,
        ledger: &mut Ledger,
        output: Option<(String, SpooledTempFile)>,
        retired: Vec<(String, Payload)>,
    ) -> Result<()> {
        self.persist(ledger, output, retired)
            .map_err(|_| anyhow::anyhow!(DENIED))
    }

    fn persist(
        &self,
        ledger: &mut Ledger,
        output: Option<(String, SpooledTempFile)>,
        mut retired: Vec<(String, Payload)>,
    ) -> Result<()> {
        let parent = self.path.parent().context(DENIED)?;
        crate::context_client::settings::no_links(parent)?;
        ensure!(paths::canonicalize(parent)? == parent, DENIED);
        platform::verify(&self._directory, true)?;
        let replace = checked_file(&self.path, false, false)?.is_some();
        // Build the first database next to the validated legacy index. The
        // atomic replacement is the only point at which old clients lose access.
        let fresh = self.db.get().is_none();
        let temp = if fresh {
            Some(temporary(parent)?)
        } else {
            None
        };
        let new_db = temp
            .as_ref()
            .map(|file| database(file.path()))
            .transpose()?;
        let db = if let Some(new_db) = &new_db {
            new_db.execute_batch("PRAGMA auto_vacuum=FULL;
                CREATE TABLE state(id INTEGER PRIMARY KEY CHECK (id=1), snapshot BLOB NOT NULL);
                CREATE TABLE outputs(id TEXT UNIQUE NOT NULL, raw_bytes INTEGER NOT NULL, zlib BLOB NOT NULL);
                CREATE TABLE legacy_cleanup(id TEXT PRIMARY KEY, bytes INTEGER NOT NULL, sha256 TEXT NOT NULL);")?;
            new_db.pragma_update(None, "application_id", APP_ID)?;
            new_db
        } else {
            ensure!(replace, DENIED);
            self.db.get().context(DENIED)?
        };
        let tx = db.unchecked_transaction()?;
        if !fresh {
            let mut remove = tx.prepare("DELETE FROM outputs WHERE id=?1")?;
            for (id, _) in &retired {
                remove.execute([id])?;
            }
        }
        for entry in &mut ledger.entries {
            if output.as_ref().is_some_and(|(id, _)| id == &entry.id) {
                continue;
            }
            if let Some(payload) = &entry.payload {
                if fresh {
                    let file = self.legacy(&entry.id, payload.bytes)?;
                    insert(&tx, &entry.id, pack(parent, file, payload)?, payload.bytes)?;
                    retired.push((entry.id.clone(), payload.clone()));
                }
            } else {
                let text = std::mem::take(&mut entry.text);
                let payload = Payload {
                    bytes: text.len() as u64,
                    sha256: format!("{:x}", Sha256::digest(text.as_bytes())),
                };
                insert(
                    &tx,
                    &entry.id,
                    pack(parent, text.as_bytes(), &payload)?,
                    payload.bytes,
                )?;
                entry.payload = Some(payload);
            }
        }
        if let Some((id, compressed)) = output {
            let entry = ledger
                .entries
                .last()
                .filter(|e| e.id == id)
                .context(DENIED)?;
            insert(
                &tx,
                &id,
                compressed,
                entry.payload.as_ref().context(DENIED)?.bytes,
            )?;
        }
        if fresh {
            for (id, payload) in retired {
                tx.execute(
                    "INSERT INTO legacy_cleanup VALUES (?1,?2,?3)",
                    params![id, i64::try_from(payload.bytes)?, payload.sha256],
                )?;
            }
        }
        tx.execute(
            "INSERT OR REPLACE INTO state VALUES (1,?1)",
            [ledger.encode()?],
        )?;
        tx.commit()?;
        if let Some(temp) = temp {
            // Close the database before replacing the file on Windows.
            drop(new_db);
            temp.as_file().sync_all()?;
            if replace {
                temp.persist(&self.path)?;
            } else {
                temp.persist_noclobber(&self.path)?;
            }
            #[cfg(unix)]
            self._directory.sync_all()?;
            self.db
                .set(database(&self.path)?)
                .map_err(|_| anyhow::anyhow!(DENIED))?;
        }
        // A crash or transient sharing error leaves a retryable, hash-bound
        // manifest. Never glob the cache directory for files to remove.
        let _ = self.cleanup_legacy();
        Ok(())
    }

    fn cleanup_legacy(&self) -> Result<()> {
        let db = self.db.get().context(DENIED)?;
        let mut query = db.prepare("SELECT id,bytes,sha256 FROM legacy_cleanup")?;
        let pending = query
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    Payload {
                        bytes: r.get::<_, i64>(1)? as u64,
                        sha256: r.get(2)?,
                    },
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        if pending.is_empty() {
            return Ok(());
        }
        let tx = db.unchecked_transaction()?;
        for (id, payload) in pending {
            if !inspect(&self.output_path(&id)?, false)? || self.discard(&id, &payload).is_ok() {
                tx.execute("DELETE FROM legacy_cleanup WHERE id=?1", [id])?;
            }
        }
        tx.commit()?;
        Ok(())
    }
}

const APP_ID: i64 = 0x4b45454c;

fn database(path: &Path) -> Result<Connection> {
    for suffix in ["-journal", "-wal", "-shm"] {
        let mut sidecar = path.as_os_str().to_owned();
        sidecar.push(suffix);
        checked_file(Path::new(&sidecar), false, false)?;
    }
    let db = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )?;
    db.execute_batch(
        "PRAGMA trusted_schema=OFF; PRAGMA synchronous=FULL; PRAGMA secure_delete=ON;",
    )?;
    Ok(db)
}

// Keep large captures off the heap. The original length and digest are
// verified before publication and again before any recovery reaches stdout.
fn pack(parent: &Path, mut source: impl Read, payload: &Payload) -> Result<SpooledTempFile> {
    let mut encoder = ZlibEncoder::new(
        spooled_tempfile_in(MEMORY_BUFFER, parent),
        Compression::default(),
    );
    let mut hash = Sha256::new();
    let mut buffer = [0; 65536];
    let mut bytes = 0;
    loop {
        let n = source.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        bytes += n as u64;
        ensure!(bytes <= payload.bytes && bytes <= CACHE_BYTES, DENIED);
        hash.update(&buffer[..n]);
        std::io::Write::write_all(&mut encoder, &buffer[..n])?;
    }
    ensure!(
        bytes == payload.bytes && format!("{:x}", hash.finalize()) == payload.sha256,
        DENIED
    );
    Ok(encoder.finish()?)
}

pub(super) fn compress(mut stage: Stage, payload: &Payload) -> Result<SpooledTempFile> {
    stage.file.rewind()?;
    pack(&location()?, stage.file, payload)
}

fn insert(db: &Connection, id: &str, mut file: SpooledTempFile, bytes: u64) -> Result<()> {
    let size = file.stream_position()?;
    file.rewind()?;
    db.execute(
        "INSERT INTO outputs(id,raw_bytes,zlib) VALUES (?1,?2,zeroblob(?3))",
        params![id, bytes as i64, size as i64],
    )?;
    let mut blob = db.blob_open("main", "outputs", "zlib", db.last_insert_rowid(), false)?;
    ensure!(io::copy(&mut file, &mut blob)? == size, DENIED);
    blob.close()?;
    Ok(())
}
