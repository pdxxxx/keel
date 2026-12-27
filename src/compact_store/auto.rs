use super::{Ledger, Project, Snapshot, ledger, private, sync};
use crate::context_client::{hash, usage};
use anyhow::{Context, Result, ensure};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    fs::File,
    io::{Seek, Write},
    path::Path,
    thread,
    time::{Duration, Instant},
};

const INTERVAL: i64 = 300;
const GRACE: i64 = 60;

#[derive(Default, Deserialize, Serialize)]
struct Schedule {
    next: i64,
    until: i64,
    ticket: String,
    cursor: usize,
}

impl Schedule {
    fn load(file: &File) -> Result<Self> {
        if file.metadata()?.len() == 0 {
            return Ok(Self::default());
        }
        Ok(serde_json::from_reader(file)?)
    }

    fn save(&self, mut file: File) -> Result<()> {
        file.rewind()?;
        let bytes = serde_json::to_vec(self)?;
        file.write_all(&bytes)?;
        file.set_len(bytes.len() as u64)?;
        Ok(())
    }

    fn reserve(&mut self, now: i64) -> Result<Option<String>> {
        if self.until > now && self.until <= now + INTERVAL + GRACE {
            return Ok(None);
        }
        self.next = self.next.clamp(now, now + INTERVAL);
        self.until = self.next + GRACE;
        self.ticket = private::opaque_id()?;
        Ok(Some(self.ticket.clone()))
    }
}

pub(super) fn reserve(store: &private::Locked, destination: &str) -> Option<String> {
    let file = store.schedule(destination, true).ok()?;
    let mut state = Schedule::load(&file).unwrap_or_default();
    let ticket = state.reserve(Utc::now().timestamp()).ok()??;
    state.save(file).ok()?;
    Some(ticket)
}

pub(super) fn launch(project: &Project, ticket: Option<String>) {
    if let Some(ticket) = ticket
        && let Ok(executable) = std::env::current_exe()
    {
        spawn(&executable, &project.root, &ticket);
    }
}

#[cfg(unix)]
fn spawn(executable: &Path, root: &Path, ticket: &str) {
    use std::os::unix::process::CommandExt;
    use std::process::{Command, Stdio};

    let mut command = Command::new(executable);
    command
        .arg("-C")
        .arg(root)
        .arg("__compact-report")
        .arg(ticket)
        .process_group(0)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    if let Ok(mut child) = command.spawn() {
        let _ = thread::Builder::new().spawn(move || {
            let _ = child.wait();
        });
    }
}

#[cfg(windows)]
fn spawn(executable: &Path, root: &Path, ticket: &str) {
    use std::{os::windows::ffi::OsStrExt, ptr::null};
    use windows_sys::Win32::{
        Foundation::CloseHandle,
        System::Threading::{CREATE_NO_WINDOW, CreateProcessW, PROCESS_INFORMATION, STARTUPINFOW},
    };

    let executable: Vec<_> = executable.as_os_str().encode_wide().chain([0]).collect();
    let mut command: Vec<_> = format!("keel -C \"{}\" __compact-report {ticket}\0", root.display())
        .encode_utf16()
        .collect();
    let relative = ["KEEL_CONTEXT_CONFIG", "KEEL_CEILING_DIRS"]
        .into_iter()
        .filter_map(std::env::var_os)
        .any(|value| std::env::split_paths(&value).any(|path| path.is_relative()));
    let directory = std::env::var_os("LOCALAPPDATA")
        .filter(|_| !relative)
        .map(|path| path.encode_wide().chain([0]).collect::<Vec<_>>());
    let startup = STARTUPINFOW {
        cb: size_of::<STARTUPINFOW>() as u32,
        ..Default::default()
    };
    let mut process = PROCESS_INFORMATION::default();
    unsafe {
        if CreateProcessW(
            executable.as_ptr(),
            command.as_mut_ptr(),
            null(),
            null(),
            0,
            CREATE_NO_WINDOW,
            null(),
            directory.as_ref().map_or(null(), |path| path.as_ptr()),
            &startup,
            &mut process,
        ) != 0
        {
            CloseHandle(process.hThread);
            CloseHandle(process.hProcess);
        }
    }
}

struct Batch<'a> {
    accepted: Vec<&'a Snapshot>,
    cursor: usize,
    remaining: bool,
    failed: bool,
}

fn eligible(root: &str, key: &str, destination: &str) -> bool {
    hash(root.as_bytes()) == key
        && Project::open(Path::new(root)).is_ok_and(|project| {
            project.key == key && usage::automatic(&project.root).as_deref() == Some(destination)
        })
}

fn send<'a>(
    project: &Project,
    destination: &str,
    ledger: &'a Ledger,
    batch: &mut Batch<'a>,
) -> Result<()> {
    let today = Utc::now().date_naive();
    let buckets = &ledger.buckets;
    let mut pending = buckets
        .iter()
        .enumerate()
        .filter(|(_, bucket)| {
            bucket.destination.as_deref() == Some(destination)
                && bucket.snapshot.revision > bucket.acknowledged
                && (0..90).contains(&bucket.age(today))
        })
        .peekable();
    if pending.peek().is_none() {
        return Ok(());
    }
    let start = Instant::now();
    let mut client = usage::Usage::connect(&project.root, destination).context("Scope changed")?;
    let roots: HashMap<_, _> = client.registered()?.into_iter().collect();
    let mut allowed = HashMap::new();
    let mut queue = Vec::new();
    for (index, bucket) in pending {
        let key = &bucket.snapshot.workspace_key;
        if *allowed.entry(key).or_insert_with(|| {
            roots
                .get(key)
                .is_some_and(|root| eligible(root, key, destination))
        }) {
            queue.push((index, &bucket.snapshot));
        }
    }
    let offset = queue.partition_point(|(index, _)| *index < batch.cursor);
    queue.rotate_left(offset);
    for (attempt, (index, snapshot)) in queue.into_iter().enumerate() {
        if attempt >= sync::BATCH || start.elapsed() >= Duration::from_secs(30) {
            batch.remaining = true;
            break;
        }
        batch.cursor = index + 1;
        match client.post(snapshot) {
            Ok(()) => batch.accepted.push(snapshot),
            Err(reason) => {
                batch.failed = true;
                if matches!(
                    reason.as_str(),
                    "HTTP 401" | "HTTP 429" | "network or timeout"
                ) {
                    break;
                }
            }
        }
    }
    Ok(())
}

pub(crate) fn worker(root: &Path, ticket: &str) -> Result<()> {
    ensure!(ledger::hex(ticket, 32), "Invalid Compact ticket");
    let project = Project::open(root)?;
    let Some(destination) = usage::automatic(&project.root) else {
        return Ok(());
    };
    let mut retry = true;
    loop {
        let (locked, ledger) = Ledger::open(&project.root, false)?;
        let file = locked
            .as_ref()
            .context("Missing store")?
            .schedule(&destination, false)?;
        let mut state = Schedule::load(&file)?;
        let now = Utc::now().timestamp();
        if state.ticket != ticket || state.next > now + INTERVAL {
            return Ok(());
        }
        if state.next > now {
            drop((file, locked, ledger));
            thread::sleep(Duration::from_secs((state.next - now) as u64));
            continue;
        }
        if usage::automatic(&project.root).as_ref() != Some(&destination) {
            return Ok(());
        }
        state.next = now + INTERVAL;
        state.ticket.clear();
        state.until = 0;
        state.save(file)?;
        drop(locked);

        let mut batch = Batch {
            cursor: state.cursor,
            accepted: Vec::new(),
            remaining: false,
            failed: false,
        };
        if send(&project, &destination, &ledger, &mut batch).is_err() {
            batch.failed = true;
        }
        let (locked, mut current) = Ledger::open(&project.root, false)?;
        if !batch.accepted.is_empty() {
            sync::acknowledge(&mut current, Some(&destination), &batch.accepted)?;
            current.save(&locked)?;
        }
        let file = locked
            .as_ref()
            .context("Missing store")?
            .schedule(&destination, false)?;
        let mut latest = Schedule::load(&file)?;
        if latest.next != state.next {
            return Ok(());
        }
        latest.cursor = batch.cursor;
        let more = batch.remaining && !batch.accepted.is_empty();
        if !latest.ticket.is_empty() || !(more || retry && batch.failed) {
            return latest.save(file);
        }
        retry = more;
        latest.ticket = ticket.to_owned();
        latest.until = latest.next + GRACE;
        latest.save(file)?;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_ticket_per_window_and_abandoned_worker_recovers() {
        let mut schedule = Schedule::default();
        let first = schedule.reserve(100).unwrap().unwrap();
        assert_eq!(schedule.next, 100);
        assert_eq!(schedule.reserve(101).unwrap(), None);
        let second = schedule.reserve(100 + GRACE).unwrap().unwrap();
        assert_ne!(first, second);
        schedule.until = 0;
        schedule.next = 100 + GRACE + INTERVAL;
        assert!(schedule.reserve(170).unwrap().is_some());
        assert_eq!(schedule.next, 460);
        assert!(schedule.reserve(459).unwrap().is_none());
        assert!(schedule.reserve(460).unwrap().is_none());
        assert!(schedule.reserve(460 + GRACE).unwrap().is_some());
    }
}
