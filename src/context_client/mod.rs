mod lifecycle;
mod live;
pub(crate) mod settings;
mod transport;
pub(crate) mod usage;
mod watch;
pub(crate) use lifecycle::prune;
pub(crate) use watch::{Watch, WatchPool};

use crate::{git, linked, mem, paths, rules};
use anyhow::{Context, Result, bail, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use flate2::{Compression, write::GzEncoder};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use settings::{Settings, SyncMem};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, HashMap},
    fs,
    io::{Read, Write},
    path::{Component, Path, PathBuf},
    sync::{
        Arc, LazyLock, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant, UNIX_EPOCH},
};
use ureq::OrAnyStatus;

const MAX_FILE: u64 = 2 * 1024 * 1024;
static SYNC_LOCKS: LazyLock<Mutex<HashMap<PathBuf, Arc<Mutex<()>>>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

fn sync_lock(root: &Path) -> Arc<Mutex<()>> {
    let mut locks = SYNC_LOCKS.lock().unwrap_or_else(|error| error.into_inner());
    locks.retain(|_, lock| Arc::strong_count(lock) > 1);
    locks.entry(root.to_owned()).or_default().clone()
}

pub(crate) fn check_cancel(cancel: Option<&AtomicBool>) -> Result<()> {
    ensure!(
        !cancel.is_some_and(|flag| flag.load(Ordering::Relaxed)),
        transport::Reason::ClientCancelled
    );
    Ok(())
}

pub(crate) fn hash(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

pub(crate) fn workspace(root: &Path) -> Result<(PathBuf, String)> {
    let root = paths::canonicalize(root)?;
    let mut user_roots = Vec::new();
    if let Some(home) = paths::home_dir() {
        user_roots.push(home.join(".config/keel"));
        user_roots.push(home);
    }
    if cfg!(windows)
        && let Some(appdata) = std::env::var_os("APPDATA")
    {
        user_roots.push(PathBuf::from(appdata).join("keel"));
    }
    ensure!(
        !user_roots
            .iter()
            .any(|path| paths::canonicalize(path).is_ok_and(|path| path == root)),
        "Remote context cannot use HOME or the user configuration directory as a repository"
    );
    ensure!(
        paths::nearest_repo(&root) == Some(root.as_path()),
        "Remote context requires a real repository marker outside HOME"
    );
    Ok((root.clone(), hash(paths::display(&root).as_bytes())))
}

pub(crate) fn redact(text: &str) -> String {
    static SECRETS: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(
        r"(?s)-----BEGIN [A-Z0-9 ]*PRIVATE KEY-----.*?(?:-----END [A-Z0-9 ]*PRIVATE KEY-----|$)|(?i-u:\b(?:sk-[a-z0-9_-]{8,}|gh[pousr]_[a-z0-9_]{8,}|AKIA[A-Z0-9]{16})\b|\bBearer[ \t]+[a-z0-9._~+/=-]+)"
    ).expect("static secret pattern")
    });
    SECRETS.replace_all(text, "[REDACTED]").into_owned()
}

struct Client<'a> {
    settings: Settings,
    agent: ureq::Agent,
    cancel: Option<&'a AtomicBool>,
    deadline: Option<Instant>,
}

#[derive(Debug)]
struct HttpStatus {
    status: u16,
    invalid_base_snapshot: bool,
    invalid_snapshot: bool,
    search_reason: Option<String>,
}

impl std::fmt::Display for HttpStatus {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "Remote context HTTP status {}", self.status)
    }
}

impl std::error::Error for HttpStatus {}

impl HttpStatus {
    fn from_response(status: u16, response: ureq::Response, code_search: bool) -> Self {
        let mut bytes = Vec::new();
        let code = if (status == 400 || (code_search && matches!(status, 408 | 429 | 500..=599)))
            && response
                .into_reader()
                .take(16_385)
                .read_to_end(&mut bytes)
                .is_ok()
            && bytes.len() <= 16_384
        {
            serde_json::from_slice::<Value>(&bytes)
                .ok()
                .and_then(|body| {
                    body["error"]
                        .as_str()
                        .or_else(|| body["error"]["code"].as_str())
                        .or_else(|| body["code"].as_str())
                        .map(str::to_owned)
                })
        } else {
            None
        };
        Self {
            status,
            invalid_base_snapshot: status == 400
                && code.as_deref() == Some("invalid_base_snapshot"),
            invalid_snapshot: status == 400 && code.as_deref() == Some("invalid_snapshot"),
            search_reason: code.filter(|reason| {
                matches!(
                    reason.as_str(),
                    "search_timeout"
                        | "database_timeout"
                        | "database_error"
                        | "llm_timeout"
                        | "llm_capacity"
                )
            }),
        }
    }
}

impl<'a> Client<'a> {
    fn new(root: &Path) -> Result<Self> {
        Self::cancellable(root, None)
    }

    fn cancellable(root: &Path, cancel: Option<&'a AtomicBool>) -> Result<Self> {
        Self::with_budget(root, cancel, None)
    }

    fn with_budget(
        root: &Path,
        cancel: Option<&'a AtomicBool>,
        budget_ms: Option<u64>,
    ) -> Result<Self> {
        check_cancel(cancel)?;
        let settings = settings::load_with_budget(root, budget_ms)?;
        ensure!(
            settings.enabled,
            "Remote context is not configured or is disabled"
        );
        let agent = ureq::AgentBuilder::new()
            .timeout(Duration::from_millis(settings.timeout_ms))
            .redirects(0)
            .build();
        Ok(Self {
            settings,
            agent,
            cancel,
            deadline: None,
        })
    }

    fn request(
        &self,
        method: &str,
        route: &str,
        body: Option<&Value>,
        gzip: bool,
    ) -> Result<Value> {
        check_cancel(self.cancel)?;
        let mut request = self
            .agent
            .request(method, &format!("{}{route}", self.settings.url))
            .set("Authorization", &format!("Bearer {}", self.settings.key));
        if let Some(deadline) = self.deadline {
            let left = deadline
                .checked_duration_since(Instant::now())
                .ok_or(transport::Reason::DeadlineExceeded)?;
            request = request.timeout(left.min(Duration::from_millis(self.settings.timeout_ms)));
        }
        let response = if let Some(body) = body {
            let mut bytes = serde_json::to_vec(body)?;
            if gzip {
                let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
                encoder.write_all(&bytes)?;
                bytes = encoder.finish()?;
                request = request.set("Content-Encoding", "gzip");
            }
            request
                .set("Content-Type", "application/json")
                .send_bytes(&bytes)
        } else {
            request.call()
        };
        check_cancel(self.cancel)?;
        let response = response
            .or_any_status()
            .map_err(|_| transport::Reason::NetworkError)?;
        self.read_response(response, false)
    }

    fn read_response(&self, response: ureq::Response, code_search: bool) -> Result<Value> {
        if response.status() >= 400 {
            return Err(HttpStatus::from_response(response.status(), response, code_search).into());
        }
        ensure!(
            (200..300).contains(&response.status()),
            "Remote context rejected redirect"
        );
        if response.status() == 204 {
            return Ok(Value::Null);
        }
        let mut bytes = Vec::new();
        response
            .into_reader()
            .take(8 * 1024 * 1024 + 1)
            .read_to_end(&mut bytes)
            .map_err(|error| transport::Reason::response(&error))
            .context("Cannot read remote context response")?;
        ensure!(
            bytes.len() <= 8 * 1024 * 1024,
            "Remote context response too large"
        );
        check_cancel(self.cancel)?;
        serde_json::from_slice(&bytes)
            .map_err(|_| anyhow::anyhow!("Invalid remote context response"))
    }
}

#[derive(Default, Serialize, Deserialize)]
struct State {
    #[serde(default)]
    root_path: Option<String>,
    #[serde(default)]
    volume: Option<lifecycle::Volume>,
    snapshot: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pending: Option<PendingUpload>,
    files: BTreeMap<String, FileState>,
    sessions: BTreeMap<String, mem::SyncCursor>,
}

#[derive(Serialize, Deserialize)]
struct PendingUpload {
    manifest: String,
    snapshot: String,
    missing: Vec<String>,
}

#[derive(Clone, Serialize, Deserialize)]
struct FileState {
    modified: u128,
    size: u64,
    hash: String,
}

fn state_path(root: &Path, key: &str, client: &Client) -> Result<PathBuf> {
    let base = if cfg!(windows) {
        std::env::var_os("LOCALAPPDATA").map(PathBuf::from)
    } else {
        std::env::var_os("XDG_CACHE_HOME").map(PathBuf::from)
    }
    .filter(|path| path.is_absolute())
    .or_else(|| paths::home_dir().map(|home| home.join(".cache")))
    .context("No user cache directory")?;
    let path = base
        .join("keel/context")
        .join(hash(
            format!("{}\n{}", client.settings.url, client.settings.key).as_bytes(),
        ))
        .join(format!("{key}.json"));
    settings::no_links(&path)?;
    ensure!(
        !path.starts_with(root),
        "Remote context cache must be outside repository"
    );
    Ok(path)
}

fn load_state(path: &Path) -> State {
    fs::read(path)
        .ok()
        .and_then(|data| serde_json::from_slice(&data).ok())
        .unwrap_or_default()
}

fn save_state(path: &Path, state: &State) -> Result<()> {
    settings::no_links(path)?;
    fs::create_dir_all(path.parent().context("Invalid cache path")?)?;
    paths::write_bytes(path, &serde_json::to_vec(state)?, path.exists())
}

fn safe_file(root: &Path, path: &str) -> Result<PathBuf> {
    ensure!(
        !path.is_empty() && !path.contains(['\\', ':']),
        "Unsafe remote context path"
    );
    let relative = Path::new(path);
    ensure!(
        relative
            .components()
            .all(|part| matches!(part, Component::Normal(_))),
        "Unsafe remote context path"
    );
    let candidate = root.join(relative);
    settings::no_links(&candidate)?;
    let canonical = paths::canonicalize(&candidate)?;
    ensure!(
        canonical.starts_with(root) && canonical.is_file(),
        "Remote context path escapes repository"
    );
    Ok(canonical)
}

fn scan(
    root: &Path,
    settings: &Settings,
    old: &BTreeMap<String, FileState>,
    cancel: Option<&AtomicBool>,
    deadline: Option<Instant>,
    mut gaps: Option<&mut usize>,
) -> Result<BTreeMap<String, FileState>> {
    let secret_files = settings::secret_files(root);
    let mut ignores = ignore::gitignore::GitignoreBuilder::new(root);
    for pattern in &settings.ignore {
        ignores.add_line(None, pattern)?;
    }
    let ignores = ignores.build()?;
    let mut builder = ignore::WalkBuilder::new(root);
    builder
        .hidden(false)
        .follow_links(false)
        .require_git(false)
        .add_custom_ignore_filename(".keelignore");
    builder.filter_entry(|entry| {
        !matches!(
            entry.file_name().to_str(),
            Some(".git" | ".keel" | "node_modules" | "target")
        )
    });
    let mut files = BTreeMap::new();
    let dirty = watch::Changes::at(root);
    for entry in builder.build() {
        check_cancel(cancel)?;
        ensure!(
            deadline.is_none_or(|until| Instant::now() < until),
            "Search scan budget exhausted"
        );
        let entry = match entry {
            Ok(entry) => entry,
            Err(error) => {
                if let Some(count) = gaps.as_mut() {
                    **count += 1;
                    continue;
                }
                return Err(error.into());
            }
        };
        if !entry.file_type().is_some_and(|kind| kind.is_file()) {
            continue;
        }
        if ignores
            .matched_path_or_any_parents(entry.path(), false)
            .is_ignore()
        {
            continue;
        }
        let path = paths::relative(root, entry.path());
        if path
            .split('/')
            .any(|part| part == ".env" || part.starts_with(".env."))
            || path.ends_with(".pem")
            || path.ends_with(".key")
        {
            continue;
        }
        let inspect = || -> Result<Option<FileState>> {
            let real = safe_file(root, &path).with_context(|| format!("Cannot scan {path}"))?;
            if secret_files.contains(&real) {
                return Ok(None);
            }
            let meta = fs::metadata(&real)?;
            if meta.len() > MAX_FILE {
                return Ok(None);
            }
            let timestamp = meta.modified()?;
            let modified = timestamp
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos();
            if !dirty.affects(&real)
                && timestamp
                    .elapsed()
                    .is_ok_and(|age| age > Duration::from_secs(30))
                && let Some(previous) = old
                    .get(&path)
                    .filter(|previous| previous.modified == modified && previous.size == meta.len())
            {
                return Ok(Some(previous.clone()));
            }
            let bytes = bounded_read(&real)?;
            if bytes.contains(&0) || std::str::from_utf8(&bytes).is_err() {
                return Ok(None);
            }
            Ok(Some(FileState {
                modified,
                size: bytes.len() as u64,
                hash: hash(&bytes),
            }))
        };
        match inspect() {
            Ok(Some(file)) => {
                files.insert(path, file);
            }
            Ok(None) => {}
            Err(error) => {
                if let Some(count) = gaps.as_mut() {
                    **count += 1;
                } else {
                    return Err(error);
                }
            }
        }
    }
    Ok(files)
}

fn bounded_read(path: &Path) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    fs::File::open(path)?
        .take(MAX_FILE + 1)
        .read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() as u64 <= MAX_FILE,
        "File exceeds remote context size limit"
    );
    Ok(bytes)
}

pub(crate) fn sync(root: &Path, mem_only: bool, code_only: bool) -> Result<Value> {
    sync_until(root, mem_only, code_only, None, None, true)
}

fn sync_until(
    root: &Path,
    mem_only: bool,
    code_only: bool,
    cancelled: Option<&AtomicBool>,
    deadline: Option<Instant>,
    prune: bool,
) -> Result<Value> {
    let check_cancel = || -> Result<()> {
        ensure!(
            !cancelled.is_some_and(|flag| flag.load(std::sync::atomic::Ordering::Relaxed)),
            "Remote context sync cancelled"
        );
        Ok(())
    };
    check_cancel()?;
    let (root, key) = workspace(root)?;
    let lock = sync_lock(&root);
    let _guard = lock
        .try_lock()
        .map_err(|_| anyhow::anyhow!("Remote context sync already in progress"))?;
    let mut client = Client::cancellable(&root, cancelled)?;
    client.deadline = deadline;
    let cache = state_path(&root, &key, &client)?;
    let mut state = load_state(&cache);
    state.root_path = Some(paths::display(&root));
    state.volume = lifecycle::Volume::capture(&root);
    let identity = git::worktree_identity(&root);
    let metadata = serde_json::to_value(&identity)?;
    let mut report = json!({"workspaceKey": key});
    if !mem_only {
        let dirty = watch::Changes::at(&root);
        let files = scan(
            &root,
            &client.settings,
            &state.files,
            cancelled,
            deadline,
            None,
        )?;
        let manifest: Vec<_> = files
            .iter()
            .map(|(path, file)| json!({"path": path, "blobHash": file.hash, "size": file.size}))
            .collect();
        check_cancel()?;
        let mut diff = json!({
            "workspaceKey": key, "displayName": root.file_name().unwrap_or_default().to_string_lossy(),
            "rootPath": paths::display(&root), "baseSnapshotId": state.snapshot, "files": manifest
        });
        diff.as_object_mut()
            .unwrap()
            .extend(metadata.as_object().unwrap().clone());
        let manifest_hash = hash(&serde_json::to_vec(&diff)?);
        let pending = state
            .pending
            .take()
            .filter(|saved| saved.manifest == manifest_hash && !saved.missing.is_empty());
        let response = if let Some(saved) = pending {
            json!({"snapshotId":saved.snapshot,"missingBlobs":saved.missing,"resumed":true})
        } else {
            match client.request("POST", "/v1/sync/diff", Some(&diff), false) {
                Err(error)
                    if state.snapshot.is_some()
                        && error
                            .downcast_ref::<HttpStatus>()
                            .is_some_and(|error| error.invalid_base_snapshot) =>
                {
                    state.snapshot = None;
                    save_state(&cache, &state).context("Cannot clear stale snapshot state")?;
                    diff["baseSnapshotId"] = Value::Null;
                    check_cancel()?;
                    client.request("POST", "/v1/sync/diff", Some(&diff), false)?
                }
                response => response?,
            }
        };
        let snapshot = response["snapshotId"]
            .as_str()
            .context("Missing snapshotId")?;
        let missing = response["missingBlobs"]
            .as_array()
            .context("Missing missingBlobs")?;
        let mut blobs = Vec::new();
        let mut batch_size = 0;
        let paths_by_hash = files
            .iter()
            .map(|(path, file)| (file.hash.as_str(), path))
            .collect::<HashMap<_, _>>();
        let hashes = missing
            .iter()
            .map(|value| {
                value
                    .as_str()
                    .filter(|hash| paths_by_hash.contains_key(hash))
                    .context("Server requested unknown blob")
            })
            .collect::<Result<Vec<_>>>()?;
        let mut acknowledged = 0;
        for (index, wanted) in hashes.iter().copied().enumerate() {
            check_cancel()?;
            let path = paths_by_hash[wanted];
            let bytes = bounded_read(&safe_file(&root, path)?)?;
            ensure!(
                hash(&bytes) == wanted,
                "File changed during sync; retry catch-up"
            );
            batch_size += bytes.len();
            blobs.push(json!({"blobHash": wanted, "contentBase64": STANDARD.encode(bytes)}));
            if batch_size >= 4 * 1024 * 1024 || index + 1 == hashes.len() {
                let uploaded = client.request(
                    "POST",
                    "/v1/sync/blobs",
                    Some(&json!({"snapshotId": snapshot, "blobs": blobs})),
                    true,
                );
                match uploaded {
                    Ok(result) => {
                        if index + 1 == hashes.len() && result["snapshotReady"] == false {
                            save_state(&cache, &state)?;
                            bail!(
                                "Snapshot still awaiting blobs; retained previous search baseline"
                            );
                        }
                        acknowledged = index + 1;
                    }
                    Err(error) => {
                        check_cancel()?;
                        if live::recoverable(&error)
                            && !error
                                .downcast_ref::<HttpStatus>()
                                .is_some_and(|status| status.status == 404)
                        {
                            state.pending = Some(PendingUpload {
                                manifest: manifest_hash,
                                snapshot: snapshot.to_owned(),
                                missing: hashes[acknowledged..]
                                    .iter()
                                    .map(|hash| (*hash).to_owned())
                                    .collect(),
                            });
                        }
                        save_state(&cache, &state)?;
                        return Err(error);
                    }
                }
                blobs.clear();
                batch_size = 0;
            }
        }
        check_cancel()?;
        state.snapshot = Some(snapshot.to_owned());
        state.files = files;
        report["code"] = response;
        save_state(&cache, &state).context("Cannot persist code sync state")?;
        dirty.acknowledge(&root);
    }
    if !code_only && client.settings.sync_mem != SyncMem::Off {
        check_cancel()?;
        let mut cursors = state.sessions.clone();
        let sessions = mem::sync_sessions(
            &root,
            client.settings.sync_mem == SyncMem::KeelOnly,
            false,
            &mut cursors,
        )?;
        let mut accepted = 0_u64;
        let mut queued = 0_u64;
        for session in sessions {
            for turns in session["turns"]
                .as_array()
                .context("Invalid local memory turns")?
                .chunks(64)
            {
                check_cancel()?;
                let mut batch = session.clone();
                batch["turns"] = json!(turns);
                batch["fromTurn"] = turns[0]["turnNo"].clone();
                let mut memory = json!({
                    "workspaceKey": key,
                    "displayName": root.file_name().unwrap_or_default().to_string_lossy(),
                    "rootPath": paths::display(&root), "sessions": [batch]
                });
                memory
                    .as_object_mut()
                    .unwrap()
                    .extend(metadata.as_object().unwrap().clone());
                let response = client.request("POST", "/v1/sync/mem", Some(&memory), true)?;
                let count = response["acceptedTurns"]
                    .as_u64()
                    .context("Missing acceptedTurns")?;
                ensure!(
                    count == turns.len() as u64,
                    "Remote context did not acknowledge all memory turns; cursor retained"
                );
                accepted += count;
                queued += response["queuedMemJobs"].as_u64().unwrap_or_default();
            }
        }
        report["mem"] = json!({"acceptedTurns":accepted,"queuedMemJobs":queued});
        check_cancel()?;
        state.sessions = cursors;
        save_state(&cache, &state)?;
    }
    if prune {
        lifecycle::auto_prune(&root, &key, &client, &identity, &mut report);
    }
    Ok(report)
}

pub(crate) fn status(root: &Path) -> Result<Value> {
    status_cancellable(root, None)
}

pub(crate) fn status_cancellable(root: &Path, cancel: Option<&AtomicBool>) -> Result<Value> {
    check_cancel(cancel)?;
    let (root, key) = workspace(root)?;
    let settings = settings::load(&root)?;
    if !settings.enabled {
        return Ok(
            json!({"configured": false, "workspaceKey": key, "configSource": settings.config_source}),
        );
    }
    let client = Client::cancellable(&root, cancel)?;
    let mut response = client.request(
        "GET",
        &format!("/v1/status?workspaceKey={key}"),
        None,
        false,
    )?;
    ensure!(
        response.is_object(),
        "Invalid remote context status response"
    );
    response["configSource"] = json!(client.settings.config_source);
    Ok(response)
}

#[allow(dead_code)]
pub(crate) fn delete(root: &Path) -> Result<Value> {
    let (root, key) = workspace(root)?;
    Client::new(&root)?.request("DELETE", &format!("/v1/workspaces/{key}"), None, false)
}

pub(crate) struct Search<'a> {
    pub query: &'a str,
    pub scope: &'a str,
    pub limit: usize,
    pub max_chars: Option<usize>,
    pub paths: &'a [String],
    pub lexical: bool,
    pub deep: bool,
    pub catch_up: bool,
}

impl Search<'_> {
    fn mode_and_budget(&self) -> Result<(&'static str, Option<u64>)> {
        let (mode, budget_ms) = match (self.lexical, self.deep) {
            (true, true) => bail!("deep and lexical cannot be combined"),
            (true, false) => ("lexical", 8_000),
            (false, true) => ("deep", 120_000),
            (false, false) => ("auto", 50_000),
        };
        Ok((mode, (self.scope == "code").then_some(budget_ms)))
    }
}

pub(crate) fn search(
    root: &Path,
    options: linked::Options<'_>,
    request: Search<'_>,
) -> Result<Value> {
    search_cancellable(root, options, request, None)
}

pub(crate) fn search_cancellable(
    root: &Path,
    options: linked::Options<'_>,
    request: Search<'_>,
    cancel: Option<&AtomicBool>,
) -> Result<Value> {
    let (mode, budget_ms) = request.mode_and_budget()?;
    let started = Instant::now();
    let client = Client::with_budget(root, cancel, budget_ms)?;
    let code = request.scope == "code";
    let deadline = started + Duration::from_millis(client.settings.timeout_ms);
    let mut transport = code.then(transport::Trace::new);
    let selection = options.resolve(root)?;
    let mut targets = Vec::new();
    let mut local = BTreeMap::new();
    let mut warnings = Vec::new();
    let mut views = BTreeMap::new();
    let mut refresh = Vec::new();
    let mut filters = globset::GlobSetBuilder::new();
    for pattern in request.paths {
        filters.add(globset::Glob::new(pattern)?);
    }
    let filters = filters.build()?;
    let sync_deadline = started + Duration::from_millis(client.settings.timeout_ms.min(400));
    let mut sync_ms = 0;
    for target in &selection.targets {
        check_cancel(cancel)?;
        let (root, key) = workspace(&target.root)?;
        let target_client = Client::new(&root)?;
        ensure!(
            target_client.settings.url == client.settings.url
                && target_client.settings.key == client.settings.key,
            "Linked repositories must use the same context endpoint and key"
        );
        let cache = state_path(&root, &key, &client)?;
        let state = load_state(&cache);
        let mut snapshot = state.snapshot.clone();
        if request.catch_up {
            if code && state.snapshot.is_some() {
                refresh.push(root.clone());
            } else {
                let before = Instant::now();
                if let Err(error) = sync_until(
                    &root,
                    !code,
                    code,
                    cancel,
                    code.then_some(sync_deadline),
                    false,
                ) {
                    warnings.push(error.to_string());
                }
                sync_ms += before.elapsed().as_millis();
                snapshot = load_state(&cache).snapshot;
            }
        }
        targets.push(json!({"workspaceKey": key, "snapshotId": snapshot}));
        if code {
            views.insert(key.clone(), live::View::new(target_client.settings, state));
        }
        local.insert(key, root);
    }
    let mut payload = json!({
        "targets": targets, "query": request.query, "scope": request.scope, "maxResults": request.limit,
        "pathGlobs": (!request.paths.is_empty()).then_some(request.paths), "mode": mode
    });
    let remote = std::thread::scope(|scope| -> Result<_> {
        let retrieve = scope.spawn(|| {
            if let Some(trace) = &mut transport {
                trace.retrieve(&client, &mut payload, deadline)
            } else {
                client.request("POST", "/v1/retrieve", Some(&payload), false)
            }
        });
        let before = Instant::now();
        let catch_up = scope.spawn(move || {
            let errors = refresh
                .iter()
                .filter_map(|target| {
                    sync_until(target, false, true, cancel, Some(sync_deadline), false)
                        .err()
                        .map(|error| error.to_string())
                })
                .collect::<Vec<_>>();
            (errors, before.elapsed().as_millis())
        });
        for (key, view) in &mut views {
            if let Err(error) = view.prepare(&local[key], &filters, cancel) {
                warnings.push(format!("Worktree coverage incomplete: {error}"));
            }
        }
        let (errors, elapsed) = catch_up
            .join()
            .map_err(|_| anyhow::anyhow!("Sync worker failed"))?;
        warnings.extend(errors);
        sync_ms += elapsed;
        retrieve
            .join()
            .map_err(|_| anyhow::anyhow!("Retrieval worker failed"))
    })?;
    check_cancel(cancel)?;
    let response = match remote {
        Ok(value) => value,
        Err(error) if code && live::recoverable(&error) => {
            warnings.push(format!(
                "Remote search unavailable; local results only: {error}"
            ));
            let reason = error
                .downcast_ref::<HttpStatus>()
                .and_then(|status| status.search_reason.as_deref())
                .unwrap_or("remote_unavailable");
            json!({"hits":[],"mode":"local","availability":"partial","freshness":"unknown","degradedReason":reason})
        }
        Err(error) => return Err(error),
    };
    let hydrate_started = Instant::now();
    let max_chars = request.max_chars.unwrap_or(client.settings.max_chars);
    let mut remaining = max_chars;
    let mut hits = Vec::new();
    let mut pointers = response["hits"]
        .as_array()
        .context("Missing retrieve hits")?
        .clone();
    if code {
        let mut current = Vec::new();
        for (key, view) in &views {
            let root = &local[key];
            let missing = response["missingTargets"]
                .as_array()
                .is_some_and(|targets| targets.iter().any(|target| target.as_str() == Some(key)));
            let full = response["mode"] == "local"
                || response["availability"] == "no_snapshot"
                || response["snapshotRebased"] == true
                || missing;
            current.extend(view.matches(root, key, &request, full, cancel, &mut warnings)?);
        }
        current.sort_by_key(|hit| std::cmp::Reverse(hit["score"].as_u64().unwrap_or_default()));
        let mut priority = Vec::new();
        for pointer in current {
            let same_file = pointers.iter().any(|remote| {
                remote["path"] == pointer["path"]
                    && (remote["workspaceKey"] == pointer["workspaceKey"] || local.len() == 1)
                    && (remote["blobHash"] == pointer["blobHash"]
                        || remote["symbol"].as_str() == Some(request.query.trim()))
            });
            if !same_file && pointer["score"].as_u64().unwrap_or_default() >= 60 {
                priority.push(pointer);
            } else {
                pointers.push(pointer);
            }
        }
        priority.append(&mut pointers);
        pointers = priority;
    }
    let mut seen = std::collections::BTreeSet::new();
    for pointer in &pointers {
        check_cancel(cancel)?;
        if remaining == 0 || hits.len() >= request.limit {
            break;
        }
        let key = pointer["workspaceKey"]
            .as_str()
            .or_else(|| (local.len() == 1).then(|| local.keys().next().unwrap().as_str()))
            .context("Missing hit workspaceKey for multi-repo response")?;
        let root = local
            .get(key)
            .context("Hit belongs to an unrequested workspace")?;
        let hydrated = if code {
            views[key].hydrate_current(root, pointer, &request, remaining)
        } else {
            hydrate(root, pointer, request.scope, remaining)
        };
        match hydrated {
            Ok(mut hit) => {
                if code && !seen.insert((key, hit["path"].to_string(), hit["startLine"].as_u64())) {
                    continue;
                }
                let text = hit["text"]
                    .as_str()
                    .unwrap_or_default()
                    .chars()
                    .take(remaining)
                    .collect::<String>();
                remaining -= text.chars().count();
                hit["text"] = json!(text);
                hits.push(hit);
            }
            Err(_) => warnings.push("Skipped unavailable or unsafe local hit".to_owned()),
        }
    }
    let mut output = json!({"mode": response["mode"],
        "freshness": response["freshness"], "indexingPending": response["indexingPending"], "hits": hits,
        "warnings": warnings, "truncated": remaining == 0});
    for field in [
        "availability",
        "searchable",
        "semanticCoverage",
        "jobs",
        "missingTargets",
        "snapshots",
        "snapshotRebased",
    ] {
        if let Some(value) = response.get(field) {
            output[field] = value.clone();
        }
    }
    if let Some(trace) = transport {
        if response["mode"] == "local" || response["availability"] == "no_snapshot" {
            output["searchable"] = json!(true);
            output["availability"] = json!("partial");
        }
        output["clientTimingsMs"] = json!({
            "syncMs": sync_ms, "retrieveMs": trace.retrieve_ms(),
            "hydrateMs": hydrate_started.elapsed().as_millis(), "totalMs": started.elapsed().as_millis()
        });
        output["transport"] = json!(trace);
        add_search_diagnostics(&mut output, &response);
    } else {
        output["degradedReason"] = response["degradedReason"].clone();
        if let Some(timings) = response.get("timingsMs") {
            output["timingsMs"] = timings.clone();
        }
    }
    linked::note_skips(&mut output, &selection);
    output["root"] = json!(paths::display(root));
    output["rootFallback"] = json!(false);
    check_cancel(cancel)?;
    fit_budget(&mut output, max_chars)?;
    Ok(output)
}

fn diagnostic_code(value: &Value) -> Option<&str> {
    value.as_str().filter(|code| {
        !code.is_empty()
            && code.len() <= 48
            && code
                .bytes()
                .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_')
    })
}

fn stage_outcome(entry: &Value) -> Option<Value> {
    let stage = entry["stage"].as_str()?;
    if !matches!(stage, "validation" | "planner" | "recall" | "rerank") {
        return None;
    }
    let outcome = diagnostic_code(&entry["outcome"])?;
    let mut result = json!({
        "stage": stage, "outcome": outcome, "durationMs": entry["durationMs"].as_u64(),
        "reason": diagnostic_code(&entry["reason"])
    });
    if let Some(tokens) = entry["requestedOutputTokens"]
        .as_u64()
        .and_then(|number| u32::try_from(number).ok())
    {
        result["requestedOutputTokens"] = json!(tokens);
    }
    if let Some(consumed) = entry["possiblyConsumed"].as_bool() {
        result["possiblyConsumed"] = json!(consumed);
    }
    Some(result)
}

fn add_search_diagnostics(output: &mut Value, response: &Value) {
    output["degradedReason"] = json!(diagnostic_code(&response["degradedReason"]));
    output["planCacheHit"] = json!(response["planCacheHit"] == true);
    if let Some(entries) = response["recallIssues"].as_array() {
        let mut issues = Vec::new();
        for entry in entries {
            let (Some(source), Some(reason)) = (entry["source"].as_str(), entry["reason"].as_str())
            else {
                continue;
            };
            if matches!(
                source,
                "baseline"
                    | "symbol"
                    | "semantic"
                    | "context"
                    | "graph"
                    | "hydration"
                    | "memory"
                    | "metadata"
                    | "expansion"
                    | "target"
            ) && matches!(
                reason,
                "database_error" | "database_timeout" | "search_timeout"
            ) && !issues.contains(&(source, reason))
            {
                issues.push((source, reason));
                if issues.len() == 30 {
                    break;
                }
            }
        }
        if !issues.is_empty() {
            output["recallIssues"] = Value::Array(
                issues
                    .into_iter()
                    .map(|(source, reason)| json!({"source":source,"reason":reason}))
                    .collect(),
            );
        }
    }
    if let Some(stages) = response["stageOutcomes"].as_array() {
        output["stageOutcomes"] =
            Value::Array(stages.iter().take(4).filter_map(stage_outcome).collect());
    }
    if let Some(timings) = response["timingsMs"].as_object() {
        let mut safe = json!({});
        for field in ["planMs", "rawRecallMs", "recallMs", "rerankMs", "totalMs"] {
            if let Some(value) = timings
                .get(field)
                .filter(|value| value.is_null() || value.is_u64())
            {
                safe[field] = value.clone();
            }
        }
        output["timingsMs"] = safe;
    }
}

fn fit_budget(output: &mut Value, budget: usize) -> Result<()> {
    loop {
        let length = serde_json::to_string(output)?.chars().count();
        if length <= budget {
            return Ok(());
        }
        output["truncated"] = json!(true);
        let excess = length - budget;
        if let Some(field) = [
            "snapshots",
            "jobs",
            "clientTimingsMs",
            "recallIssues",
            "transport",
            "stageOutcomes",
            "timingsMs",
        ]
        .into_iter()
        .filter(|field| *field != "timingsMs" || output.get("planCacheHit").is_some())
        .find(|field| output.get(*field).is_some())
        {
            output.as_object_mut().unwrap().remove(field);
        } else if let Some(hit) = output["hits"]
            .as_array_mut()
            .and_then(|hits| hits.last_mut())
        {
            let text = hit["text"].as_str().unwrap_or_default();
            let count = text.chars().count();
            if count > 0 {
                hit["text"] = json!(
                    text.chars()
                        .take(count.saturating_sub(excess))
                        .collect::<String>()
                );
            } else {
                output["hits"].as_array_mut().unwrap().pop();
            }
        } else if output["warnings"]
            .as_array()
            .is_some_and(|warnings| !warnings.is_empty())
        {
            output["warnings"] = json!([]);
        } else if output.get("missingTargets").is_some() {
            output.as_object_mut().unwrap().remove("missingTargets");
        } else {
            bail!("maxChars is too small for remote context response metadata");
        }
    }
}

fn hydrate(root: &Path, pointer: &Value, scope: &str, budget: usize) -> Result<Value> {
    let mut hit = json!({});
    for field in [
        "kind",
        "workspaceKey",
        "path",
        "startLine",
        "endLine",
        "symbol",
        "blobHash",
        "source",
        "sessionKey",
        "turn",
        "score",
        "reason",
    ] {
        if let Some(value) = pointer.get(field) {
            hit[field] = value.clone();
        }
    }
    hit["root"] = json!(paths::display(root));
    match pointer["kind"].as_str() {
        Some("code") if scope != "mem" => {
            let path = pointer["path"].as_str().context("Missing path")?;
            let bytes = bounded_read(&safe_file(root, path)?)?;
            let text = std::str::from_utf8(&bytes)?;
            let start = pointer["startLine"]
                .as_u64()
                .filter(|line| *line > 0)
                .context("Invalid startLine")? as usize;
            let end = pointer["endLine"].as_u64().context("Invalid endLine")? as usize;
            ensure!(
                end >= start && end <= text.lines().count(),
                "Invalid line range"
            );
            let excerpt = text
                .lines()
                .skip(start - 1)
                .take(end - start + 1)
                .collect::<Vec<_>>()
                .join("\n");
            hit["text"] = json!(excerpt.chars().take(budget).collect::<String>());
            hit["stale"] = json!(pointer["blobHash"].as_str() != Some(hash(&bytes).as_str()));
            let matched = rules::matching(root, &[path.to_owned()], true)
                .unwrap_or_default()
                .into_iter()
                .filter(|rule| {
                    rule.severity == "invariant"
                        && rule
                            .lifecycle
                            .status
                            .as_deref()
                            .is_none_or(|status| status == "active")
                        && rule.lifecycle.superseded_by.is_none()
                })
                .map(|rule| rule.id)
                .collect::<Vec<_>>();
            hit["invariants"] = json!(matched);
            hit["hotspot"] = json!(
                git::hotspots(root, 100, usize::MAX)
                    .iter()
                    .any(|item| item.file == path)
            );
        }
        Some("mem") if scope != "code" => {
            let session = pointer["sessionKey"]
                .as_str()
                .context("Missing sessionKey")?;
            let turn = pointer["turn"].as_u64().context("Missing turn")? as usize;
            let detail = mem::remote_show(root, session, turn)?;
            let detail = serde_json::to_value(detail)?;
            ensure!(
                detail["summary"]["id"] == session
                    && detail["summary"]["source"] == pointer["source"],
                "Mismatched memory reference"
            );
            hit["text"] = json!(
                redact(detail["turns"][0]["text"].as_str().unwrap_or_default())
                    .chars()
                    .take(budget)
                    .collect::<String>()
            );
            hit["reference"] = detail["summary"]["file"].clone();
        }
        _ => bail!("Unexpected remote hit kind"),
    }
    Ok(hit)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn code_deadlines_cap_configured_timeouts_without_changing_memory_defaults() {
        let mode = |scope, lexical, deep| {
            Search {
                query: "needle",
                scope,
                limit: 8,
                max_chars: None,
                paths: &[],
                lexical,
                deep,
                catch_up: false,
            }
            .mode_and_budget()
        };
        for (lexical, deep, name, expected) in [
            (true, false, "lexical", 8_000),
            (false, false, "auto", 50_000),
            (false, true, "deep", 120_000),
        ] {
            let (actual, budget) = mode("code", lexical, deep).unwrap();
            assert_eq!(actual, name);
            assert_eq!(budget, Some(expected));
            for configured in [None, Some(250), Some(60_000), Some(120_000)] {
                assert_eq!(
                    settings::request_timeout_ms(configured, budget).unwrap(),
                    configured.unwrap_or(expected).min(expected)
                );
            }
            for invalid in [0, 120_001] {
                assert!(settings::request_timeout_ms(Some(invalid), budget).is_err());
            }
        }
        assert!(mode("code", true, true).is_err());
        let (_, budget) = mode("mem", false, false).unwrap();
        assert_eq!(budget, None);
        assert_eq!(settings::request_timeout_ms(None, budget).unwrap(), 60_000);
        assert_eq!(
            settings::request_timeout_ms(Some(90_000), budget).unwrap(),
            90_000
        );
    }

    #[test]
    fn diagnostics_only_copy_bounded_stage_fields_and_numeric_timings() {
        let mut output = json!({});
        let response = json!({
            "stageOutcomes": [
                {"stage":"planner","outcome":"degraded","reason":"llm_timeout","durationMs":15000,
                 "requestedOutputTokens":512,"possiblyConsumed":false,"message":"private"},
                {"stage":"recall","outcome":"degraded","reason":"database_timeout","durationMs":5},
                {"stage":"rerank","outcome":"ok","reason":"a".repeat(49),"durationMs":-1,
                 "requestedOutputTokens":-1,"possiblyConsumed":"false"},
                {"stage":"other","outcome":"ok"},
                {"stage":"validation","outcome":"ok"}
            ],
            "timingsMs":{"planMs":null,"rawRecallMs":2,"rerankMs":"private","totalMs":{},"extra":5},
            "degradedReason":"private\nmessage", "planCacheHit":"true"
        });
        add_search_diagnostics(&mut output, &response);
        assert_eq!(
            output,
            json!({
                "stageOutcomes": [
                    {"stage":"planner","outcome":"degraded","reason":"llm_timeout","durationMs":15000,
                     "requestedOutputTokens":512,"possiblyConsumed":false},
                    {"stage":"recall","outcome":"degraded","reason":"database_timeout","durationMs":5},
                    {"stage":"rerank","outcome":"ok","reason":null,"durationMs":null}
                ],
                "timingsMs":{"planMs":null,"rawRecallMs":2},
                "degradedReason":null, "planCacheHit":false
            })
        );
    }

    #[test]
    fn optional_stages_do_not_displace_the_only_hit_in_a_small_budget() {
        let mut output = json!({
            "hits":[{"text":"needle"}], "warnings":[], "truncated":false, "planCacheHit":true
        });
        let budget = output.to_string().chars().count();
        output["stageOutcomes"] = json!([{"stage":"recall","outcome":"ok","durationMs":9}]);
        fit_budget(&mut output, budget).unwrap();
        assert!(output.to_string().chars().count() <= budget);
        assert!(output.get("stageOutcomes").is_none());
        assert_eq!(output["planCacheHit"], true);
        assert_eq!(output["hits"][0]["text"], "needle");
        assert_eq!(output["truncated"], true);
    }

    #[test]
    fn redaction_preserves_prose_and_removes_multiline_keys() {
        let text = "normal prose 中文\nBearer token-value\nsk-secret123456\nghu_12345678\nAKIA1234567890123456\n-----BEGIN RSA PRIVATE KEY-----\nsecret\n-----END RSA PRIVATE KEY-----\nend";
        let result = redact(text);
        assert!(result.starts_with("normal prose 中文\n"));
        assert!(result.ends_with("\nend"));
        assert_eq!(result.matches("[REDACTED]").count(), 5);
        assert!(!result.contains("secret"));
    }

    #[test]
    fn budget_counts_json_escapes_and_unicode() {
        let mut output =
            json!({"hits":[{"text":"中文\n\"\\".repeat(100)}],"warnings":[],"truncated":false});
        fit_budget(&mut output, 100).unwrap();
        assert!(serde_json::to_string(&output).unwrap().chars().count() <= 100);
        assert_eq!(output["truncated"], true);
        assert!(fit_budget(&mut output, 1).is_err());
    }

    #[test]
    fn unsafe_portable_paths_are_rejected_before_reading() {
        let directory = tempfile::tempdir().unwrap();
        for path in [
            "../secret",
            "/secret",
            "C:/secret",
            "a/../../secret",
            "a\\secret",
            "a:stream",
            "",
        ] {
            assert!(safe_file(directory.path(), path).is_err(), "{path}");
        }
    }
}
