use super::{Client, HttpStatus, check_cancel};
use anyhow::{Result, ensure};
use serde::Serialize;
use serde_json::{Value, json};
use std::{
    error::Error,
    fmt,
    hash::{BuildHasher, RandomState},
    io::{self, Read},
    sync::atomic::{AtomicU64, Ordering},
    time::{Duration, Instant},
};
use ureq::OrAnyStatus;

const REQUEST_ID: &str = "X-Keel-Request-Id";

#[derive(Clone, Copy, Debug, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Reason {
    DnsFailure,
    ConnectTimeout,
    ConnectionRefused,
    TlsFailure,
    ConnectionReset,
    ResponseTimeout,
    ServerUnavailable,
    ClientCancelled,
    DeadlineExceeded,
    NetworkError,
}

impl fmt::Display for Reason {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::ClientCancelled => "Remote context request cancelled",
            Self::DeadlineExceeded => "Search budget exhausted",
            _ => "Remote context unavailable (network or timeout)",
        })
    }
}

impl Error for Reason {}

impl Reason {
    fn transport_error(error: &ureq::Transport, body_complete: bool) -> Self {
        if error.kind() == ureq::ErrorKind::Dns {
            return Self::DnsFailure;
        }
        let Some(source) = error.source() else {
            return Self::NetworkError;
        };
        if source.is::<ureq::rustls::Error>() {
            return Self::TlsFailure;
        }
        let Some(source) = source.downcast_ref::<io::Error>() else {
            return Self::NetworkError;
        };
        if error.kind() == ureq::ErrorKind::ConnectionFailed && !body_complete {
            match source.kind() {
                io::ErrorKind::ConnectionRefused => return Self::ConnectionRefused,
                io::ErrorKind::TimedOut => return Self::ConnectTimeout,
                _ => {}
            }
        }
        Self::io(source, body_complete)
    }

    pub(super) fn response(error: &io::Error) -> Self {
        Self::io(error, true)
    }

    fn io(error: &io::Error, reading_response: bool) -> Self {
        if error
            .get_ref()
            .is_some_and(|source| source.is::<ureq::rustls::Error>())
        {
            return Self::TlsFailure;
        }
        match error.kind() {
            io::ErrorKind::TimedOut if reading_response => Self::ResponseTimeout,
            io::ErrorKind::ConnectionReset => Self::ConnectionReset,
            _ => Self::NetworkError,
        }
    }
}

struct RequestBody<'a> {
    remaining: &'a [u8],
    complete: bool,
}

impl Read for RequestBody<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let count = self.remaining.read(buffer)?;
        self.complete = count == 0 && !buffer.is_empty();
        Ok(count)
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Trace {
    request_id: String,
    request_id_confirmed: bool,
    attempts: u8,
    reason: Option<Reason>,
    #[serde(skip)]
    elapsed: Duration,
}

impl Trace {
    pub(super) fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let number = NEXT.fetch_add(1, Ordering::Relaxed);
        let state = RandomState::new();
        let first = state.hash_one((number, false));
        let second = state.hash_one((number, true));
        Self {
            request_id: format!("{first:016x}{second:016x}"),
            request_id_confirmed: false,
            attempts: 0,
            reason: None,
            elapsed: Duration::ZERO,
        }
    }

    pub(super) fn retrieve_ms(&self) -> u128 {
        self.elapsed.as_millis().min(120_000)
    }

    pub(super) fn retrieve(
        &mut self,
        client: &Client<'_>,
        payload: &mut Value,
        deadline: Instant,
    ) -> Result<Value> {
        let result = self.attempt(client, payload, deadline).or_else(|error| {
            let rebase = error
                .downcast_ref::<HttpStatus>()
                .is_some_and(|status| status.invalid_snapshot)
                && payload["targets"].as_array().is_some_and(|targets| {
                    targets
                        .iter()
                        .any(|target| target["snapshotId"].is_string())
                });
            let retry = match error.downcast_ref::<Reason>() {
                Some(Reason::ConnectionRefused) => true,
                Some(Reason::ConnectTimeout) => client.settings.url.starts_with("http://"),
                _ => false,
            };
            if !rebase && (!retry || Instant::now() >= deadline) {
                return Err(error);
            }
            if rebase {
                for target in payload["targets"].as_array_mut().unwrap() {
                    target["snapshotId"] = Value::Null;
                }
            }
            let mut response = self.attempt(client, payload, deadline)?;
            if rebase {
                ensure!(response.is_object(), "Invalid remote search response");
                response["snapshotRebased"] = json!(true);
            }
            Ok(response)
        });
        if let Err(error) = &result {
            self.reason = error.downcast_ref::<Reason>().copied().or_else(|| {
                error
                    .is::<HttpStatus>()
                    .then_some(Reason::ServerUnavailable)
            });
        }
        result
    }

    fn attempt(
        &mut self,
        client: &Client<'_>,
        payload: &Value,
        deadline: Instant,
    ) -> Result<Value> {
        check_cancel(client.cancel)?;
        let bytes = serde_json::to_vec(payload)?;
        let mut body = RequestBody {
            remaining: &bytes,
            complete: false,
        };
        let left = deadline
            .checked_duration_since(Instant::now())
            .ok_or(Reason::DeadlineExceeded)?;
        let request = ureq::AgentBuilder::new()
            .redirects(0)
            .timeout_connect(left.min(Duration::from_secs(30)))
            .build()
            .post(&format!("{}/v1/retrieve", client.settings.url))
            .set("Authorization", &format!("Bearer {}", client.settings.key))
            .set("Content-Type", "application/json")
            .set("Content-Length", &bytes.len().to_string())
            .set(REQUEST_ID, &self.request_id);
        check_cancel(client.cancel)?;
        let start = Instant::now();
        let timeout = deadline
            .checked_duration_since(start)
            .filter(|left| !left.is_zero())
            .ok_or(Reason::DeadlineExceeded)?;
        self.attempts += 1;
        self.request_id_confirmed = false;
        let response = request.timeout(timeout).send(&mut body).or_any_status();
        let result = check_cancel(client.cancel).and_then(|()| {
            let response =
                response.map_err(|error| Reason::transport_error(&error, body.complete))?;
            self.request_id_confirmed = response.header(REQUEST_ID) == Some(&self.request_id)
                && response
                    .headers_names()
                    .iter()
                    .filter(|name| name.eq_ignore_ascii_case(REQUEST_ID))
                    .count()
                    == 1;
            client.read_response(response, true)
        });
        self.elapsed += start.elapsed();
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifications_require_typed_evidence_and_a_completed_write_for_response_timeout() {
        let agent = ureq::AgentBuilder::new()
            .resolver(|_: &str| Err(io::Error::other("tls private")))
            .build();
        let error = agent
            .get("http://127.0.0.1:1/")
            .call()
            .or_any_status()
            .unwrap_err();
        assert!(matches!(
            Reason::transport_error(&error, false),
            Reason::DnsFailure
        ));
        for (kind, complete, expected) in [
            (io::ErrorKind::TimedOut, false, "network_error"),
            (io::ErrorKind::TimedOut, true, "response_timeout"),
            (io::ErrorKind::ConnectionReset, true, "connection_reset"),
            (io::ErrorKind::ConnectionRefused, false, "network_error"),
            (io::ErrorKind::UnexpectedEof, true, "network_error"),
            (io::ErrorKind::InvalidData, false, "network_error"),
        ] {
            let error = ureq::Error::from(io::Error::new(kind, "DNS TLS connect timeout private"));
            let ureq::Error::Transport(error) = error else {
                unreachable!()
            };
            assert_eq!(json!(Reason::transport_error(&error, complete)), expected);
        }
    }
}
