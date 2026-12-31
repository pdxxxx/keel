use super::private;
use crate::context_client::hash;
use anyhow::{Context, Result, ensure};
use chrono::{DateTime, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, HashSet},
    path::Path,
};

const MAX_COUNT: u64 = 9_007_199_254_740_991;
const VERSION: u8 = 5;
const TTL: i64 = 24 * 60 * 60;
pub(super) const CACHE_BYTES: u64 = 256 * 1024 * 1024;
const MAX_OUTPUTS: usize = 1024;
const INVALID: &str = "Invalid or damaged Compact ledger";
const FULL: &str = "Compact ledger capacity reached";

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Payload {
    pub bytes: u64,
    pub sha256: String,
}

fn checksum(version: u8, body: &[u8]) -> String {
    if version == 1 {
        return hash(body);
    }
    let digest = Sha256::new().chain_update([version]).chain_update(body);
    format!("{:x}", digest.finalize())
}

pub(super) fn family(value: &str) -> &str {
    match value {
        "cargo-test" | "cargo-build" | "git-status" | "git-diff" | "git-log" | "pytest"
        | "node-test" | "rg" | "json" | "log" => value,
        "git-action" => "git-status",
        "cargo-check" | "cargo-clippy" => "cargo-build",
        "file-list" | "file-read" | "js-build" | "go-test" | "developer" | "ops-log"
        | "ops-table" => "log",
        _ => "generic",
    }
}

pub(super) fn hex(value: &str, length: usize) -> bool {
    value.len() == length
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Snapshot {
    pub workspace_key: String,
    pub source_id: String,
    pub day: String,
    pub family: String,
    pub revision: u64,
    pub runs: u64,
    pub input_chars: u64,
    pub output_chars: u64,
    pub recovered_runs: u64,
}

impl Snapshot {
    fn valid(&self) -> bool {
        hex(&self.workspace_key, 64)
            && hex(&self.source_id, 32)
            && parse_day(&self.day).is_some()
            && family(&self.family) == self.family
            && self.runs >= 1
            && self.recovered_runs <= self.runs
            && self.revision <= MAX_COUNT
            && self.revision == self.runs.saturating_add(self.recovered_runs)
            && self.input_chars <= MAX_COUNT
            && self.output_chars <= MAX_COUNT
    }

    pub(super) fn includes(&self, other: &Self) -> bool {
        self.source_id == other.source_id
            && self.workspace_key == other.workspace_key
            && self.day == other.day
            && self.family == other.family
            && self.runs >= other.runs
            && self.recovered_runs >= other.recovered_runs
            && self.input_chars >= other.input_chars
            && self.output_chars >= other.output_chars
            && (self.runs > other.runs
                || (self.input_chars == other.input_chars
                    && self.output_chars == other.output_chars))
    }
}

fn parse_day(day: &str) -> Option<NaiveDate> {
    let date = NaiveDate::parse_from_str(day, "%Y-%m-%d").ok()?;
    (day.len() == 10 && date.to_string() == day).then_some(date)
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Bucket {
    pub snapshot: Snapshot,
    pub destination: Option<String>,
    pub acknowledged: u64,
    pub expansion: u64,
}

impl Bucket {
    pub(super) fn age(&self, today: NaiveDate) -> i64 {
        (today - parse_day(&self.snapshot.day).expect("validated day")).num_days()
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Entry {
    pub id: String,
    pub source_id: String,
    pub family: String,
    pub created: i64,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub payload: Option<Payload>,
    pub partial: bool,
    pub redacted: bool,
    pub recovered: bool,
}

impl Entry {
    fn bytes(&self) -> u64 {
        self.payload
            .as_ref()
            .map_or(self.text.len() as u64, |p| p.bytes)
    }

    pub(super) fn same_capture(&self, other: &Self) -> bool {
        self.id == other.id
            && self.source_id == other.source_id
            && self.family == other.family
            && self.created == other.created
            && self.text == other.text
            && self.payload == other.payload
            && self.partial == other.partial
            && self.redacted == other.redacted
    }

    pub(super) fn current(&self, now: DateTime<Utc>) -> bool {
        (0..TTL).contains(&(now.timestamp() - self.created))
    }

    fn day(&self) -> Option<String> {
        Some(
            DateTime::from_timestamp(self.created, 0)?
                .date_naive()
                .to_string(),
        )
    }

    pub(super) fn matches(&self, snapshot: &Snapshot) -> bool {
        self.source_id == snapshot.source_id
            && self.family == snapshot.family
            && self.day().as_deref() == Some(&snapshot.day)
    }
}

#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Ledger {
    pub buckets: Vec<Bucket>,
    pub entries: Vec<Entry>,
    #[serde(skip)]
    pub(super) retired: Vec<(String, Payload)>,
    #[cfg(test)]
    #[serde(skip)]
    pub(super) budget: Option<u64>,
}

impl Ledger {
    fn validate(&self) -> Result<()> {
        let mut streams = HashMap::new();
        let mut identities = HashMap::new();
        let mut counts = HashMap::new();
        for bucket in &self.buckets {
            let snapshot = &bucket.snapshot;
            let identity = (&snapshot.workspace_key, &bucket.destination);
            ensure!(
                snapshot.valid()
                    && bucket
                        .destination
                        .as_ref()
                        .is_none_or(|value| hex(value, 64))
                    && bucket.acknowledged <= snapshot.revision
                    && (bucket.acknowledged == 0 || bucket.destination.is_some())
                    && bucket.expansion <= snapshot.output_chars
                    && bucket.expansion
                        >= snapshot.output_chars.saturating_sub(snapshot.input_chars)
                    && streams.entry(&snapshot.source_id).or_insert(identity) == &identity
                    && *identities.entry(identity).or_insert(&snapshot.source_id)
                        == &snapshot.source_id
                    && counts
                        .insert(
                            (&snapshot.source_id, snapshot.day.clone(), &snapshot.family),
                            (snapshot.runs, snapshot.recovered_runs)
                        )
                        .is_none(),
                INVALID
            );
        }
        let mut ids = HashSet::new();
        for entry in &self.entries {
            let key = (
                &entry.source_id,
                entry.day().context(INVALID)?,
                &entry.family,
            );
            let (runs, recovered) = counts.get_mut(&key).context(INVALID)?;
            ensure!(
                hex(&entry.id, 32)
                    && ids.insert(&entry.id)
                    && match &entry.payload {
                        Some(payload) =>
                            entry.text.is_empty() && payload.bytes > 0 && hex(&payload.sha256, 64),
                        None => !entry.text.is_empty(),
                    }
                    && *runs > 0
                    && (!entry.recovered || *recovered > 0),
                INVALID
            );
            *runs -= 1;
            *recovered -= u64::from(entry.recovered);
        }
        Ok(())
    }

    fn decode(bytes: &[u8]) -> Result<Self> {
        let (header, body) = bytes.split_at_checked(65).context(INVALID)?;
        ensure!(
            matches!(header[0], 1..=VERSION)
                && header[1..] == *checksum(header[0], body).as_bytes(),
            INVALID
        );
        let mut ledger: Self =
            serde_json::from_slice(body).map_err(|_| anyhow::anyhow!(INVALID))?;
        ledger.validate()?;
        ensure!(
            header[0] == VERSION || ledger.entries.iter().all(|entry| entry.payload.is_none()),
            INVALID
        );
        if matches!(header[0], 1..=3) {
            ledger.entries.clear();
        }
        Ok(ledger)
    }

    pub(super) fn encode(&self) -> Result<Vec<u8>> {
        self.validate()?;
        let mut bytes = vec![VERSION; 65];
        serde_json::to_writer(&mut bytes, self)?;
        let digest = checksum(VERSION, &bytes[65..]);
        bytes[1..65].copy_from_slice(digest.as_bytes());
        Ok(bytes)
    }

    pub(super) fn open(root: &Path, create: bool) -> Result<(Option<private::Locked>, Self)> {
        let locked = private::Locked::open(root, create)?;
        let ledger = if let Some(store) = &locked
            && let Some(bytes) = store.read()?
        {
            Self::decode(&bytes)?
        } else {
            Self::default()
        };
        Ok((locked, ledger))
    }

    pub(super) fn budget(&self) -> u64 {
        #[cfg(test)]
        if let Some(limit) = self.budget {
            return limit;
        }
        CACHE_BYTES
    }

    pub(super) fn save(&mut self, locked: &Option<private::Locked>) -> Result<()> {
        self.save_output(locked, None)
    }

    pub(super) fn save_output(
        &mut self,
        locked: &Option<private::Locked>,
        output: Option<(String, tempfile::SpooledTempFile)>,
    ) -> Result<()> {
        self.validate()?;
        self.limit_size();
        let retired = std::mem::take(&mut self.retired);
        locked
            .as_ref()
            .context(INVALID)?
            .save(self, output, retired)
    }

    pub(super) fn save_recovery(
        mut self,
        locked: Option<private::Locked>,
        now: DateTime<Utc>,
    ) -> Result<()> {
        self.expire(now);
        self.save(&locked)
    }

    // Entries are ordered least to most recently used. Keep the original capture
    // time for TTL and daily accounting, including after a successful recovery.
    fn limit_size(&mut self) {
        let mut remaining = self.budget();
        let keep = self
            .entries
            .iter()
            .rev()
            .take(MAX_OUTPUTS)
            .take_while(|entry| {
                if let Some(rest) = remaining.checked_sub(entry.bytes()) {
                    remaining = rest;
                    true
                } else {
                    false
                }
            })
            .count();
        for entry in self.entries.drain(..self.entries.len() - keep) {
            if let Some(payload) = entry.payload {
                self.retired.push((entry.id, payload));
            }
        }
    }

    // Only capture and recovery drive expiry. A sync acknowledgement must
    // not advance the retention clock or discard unrelated daily buckets.
    pub(super) fn expire(&mut self, now: DateTime<Utc>) {
        self.entries.retain_mut(|entry| {
            if now.timestamp() - entry.created < TTL {
                return true;
            }
            if let Some(payload) = entry.payload.take() {
                self.retired.push((entry.id.clone(), payload));
            }
            false
        });
        self.buckets
            .retain(|bucket| bucket.age(now.date_naive()) < 90);
    }

    pub(super) fn record(&mut self, run: Run<'_>, now: DateTime<Utc>) -> Result<Option<String>> {
        let budget = self.budget();
        // A single over-budget capture cannot fit. Avoid sacrificing the rest
        // of the cache or returning an ID that would already be unavailable.
        let transcript = run.transcript.filter(|(id, payload)| {
            if payload.bytes <= budget {
                return true;
            }
            self.retired.push((id.clone(), payload.clone()));
            false
        });
        self.expire(now);
        let day = now.date_naive().to_string();
        let family = family(run.family);
        let mut stream = None;
        let mut index = None;
        for (position, bucket) in self.buckets.iter().enumerate() {
            let snapshot = &bucket.snapshot;
            if snapshot.workspace_key == run.workspace && bucket.destination == run.destination {
                stream = Some(snapshot.source_id.clone());
                if snapshot.day == day && snapshot.family == family {
                    index = Some(position);
                    break;
                }
            }
        }
        let index = if let Some(index) = index {
            index
        } else {
            self.buckets.push(Bucket {
                snapshot: Snapshot {
                    workspace_key: run.workspace.to_owned(),
                    source_id: match stream {
                        Some(id) => id,
                        None => private::opaque_id()?,
                    },
                    day,
                    family: family.to_owned(),
                    revision: 0,
                    runs: 0,
                    input_chars: 0,
                    output_chars: 0,
                    recovered_runs: 0,
                },
                destination: run.destination,
                acknowledged: 0,
                expansion: 0,
            });
            self.buckets.len() - 1
        };
        let bucket = &mut self.buckets[index];
        let snapshot = &mut bucket.snapshot;
        snapshot.runs += 1;
        snapshot.revision += 1;
        snapshot.input_chars = snapshot
            .input_chars
            .checked_add(run.input_chars)
            .context(FULL)?;
        snapshot.output_chars = snapshot
            .output_chars
            .checked_add(run.output_chars)
            .context(FULL)?;
        ensure!(snapshot.valid(), FULL);
        bucket.expansion += run.output_chars.saturating_sub(run.input_chars);
        let Some((id, payload)) = transcript else {
            return Ok(None);
        };
        self.entries.push(Entry {
            id: id.clone(),
            source_id: snapshot.source_id.clone(),
            family: family.to_owned(),
            created: now.timestamp(),
            text: String::new(),
            payload: Some(payload),
            partial: false,
            redacted: false,
            recovered: false,
        });
        Ok(Some(id))
    }
}

pub(super) struct Run<'a> {
    pub workspace: &'a str,
    pub destination: Option<String>,
    pub family: &'a str,
    pub input_chars: u64,
    pub output_chars: u64,
    pub transcript: Option<(String, Payload)>,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn inline(ledger: &mut Ledger, now: DateTime<Utc>, text: &str, partial: bool) {
        ledger
            .record(
                Run {
                    workspace: &"d".repeat(64),
                    destination: Some("e".repeat(64)),
                    family: "log",
                    input_chars: 111,
                    output_chars: 13,
                    transcript: None,
                },
                now,
            )
            .unwrap();
        ledger.entries.push(Entry {
            id: private::opaque_id().unwrap(),
            source_id: ledger.buckets[0].snapshot.source_id.clone(),
            family: "log".into(),
            created: now.timestamp(),
            text: text.into(),
            payload: None,
            partial,
            redacted: false,
            recovered: false,
        });
    }

    #[test]
    fn cap_keeps_the_most_recent_entries_and_all_counters() {
        let mut ledger = Ledger::default();
        let now = Utc::now();
        for i in 0..MAX_OUTPUTS + 3 {
            inline(&mut ledger, now, &i.to_string(), false);
        }
        ledger.limit_size();
        assert_eq!(ledger.entries.len(), MAX_OUTPUTS);
        assert_eq!(ledger.entries[0].text, "3");
        assert_eq!(ledger.buckets[0].snapshot.runs, (MAX_OUTPUTS + 3) as u64);
    }

    #[test]
    fn retired_ids_remain_unavailable_and_buckets_survive() {
        let mut old = Ledger::default();
        let source = "untrusted_fixture_value";
        inline(&mut old, Utc::now(), source, true);
        let body = serde_json::to_vec(&old).unwrap();
        let mut bytes = vec![1];
        bytes.extend(hash(&body).as_bytes());
        bytes.extend(body);
        let loaded = Ledger::decode(&bytes).unwrap();
        assert!(loaded.entries.is_empty());
        assert_eq!(loaded.buckets[0].snapshot.runs, 1);
        assert_eq!(loaded.buckets[0].snapshot.recovered_runs, 0);
        assert!(!String::from_utf8_lossy(&loaded.encode().unwrap()).contains(source));
        bytes[0] = VERSION;
        assert!(Ledger::decode(&bytes).is_err());
    }

    #[test]
    fn earlier_formats_keep_only_validated_snapshots_and_sync_watermarks() {
        let mut old = Ledger::default();
        let now = Utc::now();
        for partial in [false, true] {
            inline(&mut old, now, "untrusted_fixture", partial);
        }
        old.entries[1].redacted = true;
        old.entries[0].recovered = true;
        old.buckets[0].snapshot.recovered_runs = 1;
        old.buckets[0].snapshot.revision += 1;
        for watermark in [0, 1, 3] {
            old.buckets[0].acknowledged = watermark;
            let expected = serde_json::to_vec(&old.buckets).unwrap();
            let body = serde_json::to_vec(&old).unwrap();
            for version in 1..VERSION {
                let mut bytes = vec![version];
                bytes.extend(checksum(version, &body).as_bytes());
                bytes.extend(&body);
                let decoded = Ledger::decode(&bytes).unwrap();
                assert_eq!(decoded.entries.is_empty(), version < 4);
                let encoded = decoded.encode().unwrap();
                assert_eq!(encoded[0], VERSION);
                assert_eq!(
                    String::from_utf8_lossy(&encoded).contains("untrusted_fixture"),
                    version == 4
                );
                let reloaded = Ledger::decode(&encoded).unwrap();
                assert_eq!(serde_json::to_vec(&reloaded.buckets).unwrap(), expected);
                bytes[0] = VERSION;
                assert!(Ledger::decode(&bytes).is_err());
                bytes[0] = version;
                bytes[5] ^= 1;
                assert!(Ledger::decode(&bytes).is_err());
            }
        }
    }

    #[test]
    fn payload_index_does_not_embed_or_limit_output() {
        let mut ledger = Ledger::default();
        for field in [
            "DB_PASSWORD",
            "service_token",
            "TEAM_API_KEY",
            "X-Auth-Token",
            "serviceAccessToken",
            "userPassword",
            "sessionSecret",
            "dbPassword",
        ] {
            let text = format!("before\n{field}\t\"untrusted_fixture\"\nafter\n");
            let payload = Payload {
                bytes: 9_000_000,
                sha256: hash(text.as_bytes()),
            };
            let id = ledger
                .record(
                    Run {
                        workspace: &"a".repeat(64),
                        destination: None,
                        family: "log",
                        input_chars: text.chars().count() as u64,
                        output_chars: 12,
                        transcript: Some((private::opaque_id().unwrap(), payload)),
                    },
                    Utc::now(),
                )
                .unwrap()
                .unwrap();
            let bytes = ledger.encode().unwrap();
            assert!(!String::from_utf8_lossy(&bytes).contains("untrusted_fixture"));
            ledger = Ledger::decode(&bytes).unwrap();
            let entry = ledger.entries.last().unwrap();
            assert_eq!(entry.id, id);
            assert!(!entry.redacted && !entry.partial);
            assert!(entry.text.is_empty());
            assert_eq!(entry.payload.as_ref().unwrap().bytes, 9_000_000);
        }
    }
}
