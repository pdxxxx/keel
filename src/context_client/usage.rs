use super::{Client, Settings, hash, settings};
use crate::compact_store::Snapshot;
use serde::Deserialize;
use std::{
    io::Read,
    path::Path,
    time::{Duration, Instant},
};

fn scope(settings: &Settings) -> Option<String> {
    if !settings.enabled || !settings.key.bytes().all(|byte| byte.is_ascii_graphic()) {
        return None;
    }
    let origin = serde_json::to_value(&settings.config_source).ok()?;
    if origin["url"] == "local" && origin["key"] != "local" {
        return None;
    }
    let url = url::Url::parse(&settings.url).ok()?;
    let loopback = match url.host()? {
        url::Host::Ipv4(address) => address.is_loopback(),
        url::Host::Ipv6(address) => address.is_loopback(),
        url::Host::Domain(_) => false,
    };
    if url.scheme() != "https" && !loopback {
        return None;
    }
    Some(hash(
        format!("{}\n{}", settings.url, settings.key).as_bytes(),
    ))
}

pub(crate) fn destination(root: &Path) -> Option<String> {
    scope(&settings::load(root).ok()?)
}

pub(crate) fn binding(root: &Path) -> (Option<String>, bool) {
    let Ok(settings) = settings::load(root) else {
        return (None, false);
    };
    let destination = scope(&settings);
    let automatic = settings.compact_auto_sync && destination.is_some();
    (destination, automatic)
}

pub(crate) fn automatic(root: &Path) -> Option<String> {
    let (destination, enabled) = binding(root);
    destination.filter(|_| enabled)
}

pub(crate) struct Usage(Client<'static>);

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Ack {
    status: String,
    revision: u64,
}

impl Usage {
    pub(crate) fn registered(&mut self) -> anyhow::Result<Vec<(String, String)>> {
        anyhow::ensure!(
            self.0.settings.compact_auto_sync,
            "Compact auto-sync disabled"
        );
        self.0.deadline = Some(Instant::now() + Duration::from_secs(10));
        super::lifecycle::registered_roots(&self.0)
    }

    pub(crate) fn connect(root: &Path, destination: &str) -> Option<Self> {
        let client = Client::new(root).ok()?;
        (scope(&client.settings)? == destination).then_some(Self(client))
    }

    pub(crate) fn post(&self, snapshot: &Snapshot) -> Result<(), String> {
        let client = &self.0;
        let body = serde_json::to_vec(snapshot).map_err(|_| "invalid snapshot")?;
        let result = client
            .agent
            .post(&format!("{}/v1/compact/usage", client.settings.url))
            .timeout(Duration::from_millis(
                client.settings.timeout_ms.min(10_000),
            ))
            .set("Authorization", &format!("Bearer {}", client.settings.key))
            .set("Content-Type", "application/json")
            .send_bytes(&body);
        let response = match result {
            Ok(response) if response.status() == 200 => response,
            Ok(response) => return Err(format!("HTTP {}", response.status())),
            Err(ureq::Error::Status(status, _)) => return Err(format!("HTTP {status}")),
            Err(_) => return Err("network or timeout".into()),
        };
        let mut bytes = Vec::new();
        response
            .into_reader()
            .take(4097)
            .read_to_end(&mut bytes)
            .map_err(|_| "incomplete response")?;
        if bytes.len() > 4096 {
            return Err("oversized acknowledgement".into());
        }
        let ack: Ack = serde_json::from_slice(&bytes).map_err(|_| "invalid acknowledgement")?;
        if ack.status == "stale" {
            return Err("stale revision; reconcile before retry".into());
        }
        if !matches!(ack.status.as_str(), "applied" | "unchanged")
            || ack.revision != snapshot.revision
        {
            return Err("unexpected status or revision".into());
        }
        Ok(())
    }
}
