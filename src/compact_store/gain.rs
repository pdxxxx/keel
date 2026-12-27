use super::{
    Project,
    ledger::{Bucket, Ledger},
    sync,
};
use anyhow::Result;
use chrono::Utc;
use serde::Serialize;
use std::collections::BTreeMap;

#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
struct Totals {
    runs: u64,
    input_chars: u64,
    output_chars: u64,
    expansion_chars: u64,
    net_saved_chars: u64,
    net_overhead_chars: u64,
    estimated_tokens_saved: f64,
    recovered_runs: u64,
    recovery_rate: Option<f64>,
}

impl Totals {
    fn accumulate(&mut self, bucket: &Bucket) {
        let snapshot = &bucket.snapshot;
        self.runs += snapshot.runs;
        self.input_chars += snapshot.input_chars;
        self.output_chars += snapshot.output_chars;
        self.expansion_chars += bucket.expansion;
        self.recovered_runs += snapshot.recovered_runs;
        self.net_saved_chars = self.input_chars.saturating_sub(self.output_chars);
        self.net_overhead_chars = self.output_chars.saturating_sub(self.input_chars);
        self.estimated_tokens_saved =
            (self.net_saved_chars as f64 - self.net_overhead_chars as f64) / 4.0;
        self.recovery_rate = Some(self.recovered_runs as f64 / self.runs as f64);
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Gain {
    auto_sync_enabled: bool,
    scope: &'static str,
    period: &'static str,
    estimate: &'static str,
    search_savings: &'static str,
    totals: Totals,
    families: BTreeMap<String, Totals>,
    #[serde(skip_serializing_if = "Option::is_none")]
    daily: Option<BTreeMap<String, Totals>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    sync: Option<sync::Report>,
}

impl Gain {
    pub(crate) fn check(&self) -> Result<()> {
        if let Some(report) = &self.sync
            && !report.dry_run
        {
            anyhow::ensure!(
                report.configured,
                "Compact sync requires an enabled, trusted context endpoint and device key"
            );
            anyhow::ensure!(
                report.rejected.is_empty(),
                "Compact sync incomplete; rejected counters remain pending"
            );
        }
        Ok(())
    }
}

pub(crate) fn gain(
    root: &std::path::Path,
    daily: bool,
    project_only: bool,
    sync: bool,
    dry_run: bool,
) -> Result<Gain> {
    let project = Project::open(root)?;
    let ledger = Ledger::open(&project.root, false)?.1;
    let today = Utc::now().date_naive();
    let project_only = project_only || sync;
    let mut report = Gain {
        auto_sync_enabled: crate::context_client::usage::automatic(&project.root).is_some(),
        scope: if project_only {
            "current project"
        } else {
            "local projects"
        },
        period: "last 90 UTC days",
        estimate: "net character difference / 4; not billable tokens",
        search_savings: "unavailable",
        totals: Totals::default(),
        families: BTreeMap::new(),
        daily: daily.then(BTreeMap::new),
        sync: None,
    };
    for bucket in &ledger.buckets {
        let snapshot = &bucket.snapshot;
        if (project_only && snapshot.workspace_key != project.key)
            || !(0..90).contains(&bucket.age(today))
        {
            continue;
        }
        report.totals.accumulate(bucket);
        report
            .families
            .entry(snapshot.family.clone())
            .or_default()
            .accumulate(bucket);
        if let Some(days) = &mut report.daily {
            days.entry(snapshot.day.clone())
                .or_default()
                .accumulate(bucket);
        }
    }
    if sync {
        report.sync = Some(sync::synchronize(&project, &ledger, dry_run, today)?);
    }
    Ok(report)
}
