use super::{
    Project,
    ledger::{Ledger, Snapshot},
};
use crate::context_client::usage;
use anyhow::{Context, Result};
use chrono::{NaiveDate, Utc};
use serde::Serialize;
use std::time::{Duration, Instant};

pub(super) const BATCH: usize = 16;

pub(super) fn acknowledge(
    current: &mut Ledger,
    destination: Option<&str>,
    accepted: &[&Snapshot],
) -> Result<()> {
    for sent in accepted {
        let bucket = current
            .buckets
            .iter_mut()
            .find(|bucket| {
                bucket.destination.as_deref() == destination && bucket.snapshot.includes(sent)
            })
            .context("Compact ledger changed; acknowledgement not recorded")?;
        bucket.acknowledged = bucket.acknowledged.max(sent.revision);
    }
    Ok(())
}

#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Report {
    pub dry_run: bool,
    pub configured: bool,
    pending_buckets: usize,
    pending_runs: u64,
    pending_input_chars: u64,
    pending_output_chars: u64,
    pending_recovered_runs: u64,
    local_only_buckets: usize,
    other_destination_buckets: usize,
    outside_window_buckets: usize,
    batch_limit: usize,
    attempted: usize,
    acknowledged: usize,
    remaining_buckets: usize,
    pub rejected: Vec<Rejection>,
}

#[derive(Serialize)]
pub(super) struct Rejection {
    day: String,
    family: String,
    revision: u64,
    reason: String,
}

fn pending<'a>(
    project: &Project,
    ledger: &'a Ledger,
    destination: Option<&str>,
    today: NaiveDate,
    report: &mut Report,
) -> Vec<&'a Snapshot> {
    let mut pending = Vec::new();
    for bucket in &ledger.buckets {
        let snapshot = &bucket.snapshot;
        if snapshot.workspace_key != project.key || snapshot.revision == bucket.acknowledged {
            continue;
        }
        if !(0..90).contains(&bucket.age(today)) {
            report.outside_window_buckets += 1;
        } else if bucket.destination.is_none() {
            report.local_only_buckets += 1;
        } else if bucket.destination.as_deref() != destination {
            report.other_destination_buckets += 1;
        } else {
            report.pending_runs += snapshot.runs;
            report.pending_input_chars += snapshot.input_chars;
            report.pending_output_chars += snapshot.output_chars;
            report.pending_recovered_runs += snapshot.recovered_runs;
            pending.push(snapshot);
        }
    }
    pending.sort_by(|left, right| left.day.cmp(&right.day));
    pending
}

pub(super) fn synchronize(
    project: &Project,
    ledger: &Ledger,
    dry_run: bool,
    today: NaiveDate,
) -> Result<Report> {
    let destination = usage::destination(&project.root);
    let mut report = Report {
        dry_run,
        configured: destination.is_some(),
        batch_limit: BATCH,
        ..Default::default()
    };
    let batch = pending(project, ledger, destination.as_deref(), today, &mut report);
    report.pending_buckets = batch.len();
    report.remaining_buckets = batch.len();
    if dry_run || batch.is_empty() {
        return Ok(report);
    }
    let client = destination
        .as_deref()
        .and_then(|scope| usage::Usage::connect(&project.root, scope))
        .context("Compact destination unavailable or changed; counters remain pending")?;
    let mut accepted = Vec::new();
    let started = Instant::now();
    for snapshot in batch.into_iter().take(BATCH) {
        if started.elapsed() >= Duration::from_secs(30) {
            break;
        }
        report.attempted += 1;
        if let Err(reason) = client.post(snapshot) {
            let stop = matches!(
                reason.as_str(),
                "HTTP 401" | "HTTP 403" | "HTTP 404" | "HTTP 429" | "network or timeout"
            );
            report.rejected.push(Rejection {
                day: snapshot.day.clone(),
                family: snapshot.family.clone(),
                revision: snapshot.revision,
                reason,
            });
            if stop {
                break;
            }
        } else {
            accepted.push(snapshot);
        }
    }
    if !accepted.is_empty() {
        let (locked, mut current) = Ledger::open(&project.root, false)?;
        acknowledge(&mut current, destination.as_deref(), &accepted)?;
        report.acknowledged = accepted.len();
        report.remaining_buckets = pending(
            project,
            &current,
            destination.as_deref(),
            Utc::now().date_naive(),
            &mut Report::default(),
        )
        .len();
        current.save(&locked)?;
    }
    Ok(report)
}
