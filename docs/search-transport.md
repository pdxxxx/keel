# Code search transport diagnostics

CLI JSON and MCP `keel_code_search` return the same optional `transport` object. For example, an indexing search can return useful hits and these fields together.

```json
{
  "freshness": "indexing",
  "transport": {
    "requestId": "c2309d2b0f354873a200fe517d82a746",
    "requestIdConfirmed": true,
    "attempts": 1,
    "reason": null
  },
  "clientTimingsMs": {"syncMs": 18, "retrieveMs": 32, "hydrateMs": 5, "totalMs": 40},
  "recallIssues": [{"source": "graph", "reason": "database_timeout"}]
}
```

Each logical code search creates a fresh opaque 32-character lowercase ASCII hex ID from randomized standard-library hashes of a process-local counter. Only its `POST /v1/retrieve` attempts send `X-Keel-Request-Id`. The local ID stays authoritative. Confirmation requires exactly one matching header on the last attempted response, including error responses. A missing header on older servers, a duplicate, a different value or an attempt without response headers gives `false`. An echoed ID supports correlation. It provides no authentication or evidence of completion or billing.

`attempts` counts calls initiated by the client, including connection failures. It can be zero when catch-up consumes the deadline. Application counters cover requests the service observed. A client timeout alone leaves service receipt, execution and cause unknown.

## Recovery and timing

The original search deadline starts before loading settings. The mode caps are 8 s for lexical, 50 s for auto and 120 s for deep. A shorter `context.timeoutMs` wins. Each attempt uses the remaining budget and a fresh agent with redirects disabled. The connect limit is the smaller of 30 s and the remaining time. OS scheduling and synchronous system DNS may exceed a timeout. The deadline bounds admission and socket budgets, with local fallback and hydration able to finish later.

One second attempt is available for a typed connection refusal or a plain HTTP connection setup timeout before sending. A 400 `invalid_snapshot` with a cached snapshot can instead spend that same slot clearing snapshot IDs, preserving other fields and returning `snapshotRebased` on success. Either path ends after the second attempt. A timeout during HTTPS setup can involve the TLS handshake, so it ends recovery. All other HTTP responses, redirects, ambiguous writes, resets, EOF, TLS rejection, cancellation and timeouts awaiting results also end recovery. Memory search, sync and other requests have their own existing behavior.

`clientTimingsMs.retrieveMs` sums monotonic elapsed time from initiating each HTTP send through response handling, including connection setup, body reads and JSON decoding. It excludes payload preparation, local scanning, catch-up and hit hydration. Whole milliseconds are truncated and capped at 120000. Concurrent work can overlap, so adding `syncMs`, `retrieveMs` and `hydrateMs` can exceed `totalMs`. Server `timingsMs` and `stageOutcomes` describe the returned result in server order.

## Final attempt reason

| `transport.reason` | Evidence from ureq 2.12.1 and the client |
| --- | --- |
| `null` | Retrieval succeeded, including success after recovery or a response with partial recall. |
| `dns_failure` | ureq `Dns`, which also covers an invalid TLS server name. |
| `connection_refused` | `ConnectionFailed` with a typed `ConnectionRefused` I/O source during setup. |
| `connect_timeout` | `ConnectionFailed` with a typed `TimedOut` I/O source during setup, including possible TLS setup. |
| `tls_failure` | A typed rustls error directly or inside an I/O error. |
| `connection_reset` | Typed `ConnectionReset` I/O error. |
| `response_timeout` | Typed `TimedOut` after the request body reader reached EOF, or during response body reads. |
| `server_unavailable` | HTTP 404, 408, 429 or 5xx triggering local fallback. The responder may be an intermediary. |
| `deadline_exceeded` | The client exhausted the budget before issuing a request. |
| `network_error` | Other transport or read failure, including ambiguous EOF, aborted connections and unclassified timeouts. |
| `client_cancelled` | Internal cancellation error. The caller receives cancellation and MCP suppresses the cancelled reply. |

HTTP denials including 401, 403 and invalid scope retain their errors. Fallback keeps local evidence and warnings. Its `degradedReason` defaults to `remote_unavailable` and can carry a recognized response code of `database_error`, `database_timeout`, `search_timeout`, `llm_timeout` or `llm_capacity` for HTTP 408, 429 and 5xx. Transport classification uses typed evidence only.

## Recall issues and output budget

`recallIssues` keeps the first occurrence of each allowed `(source, reason)` pair in order, up to 30 pairs. Allowed sources are `baseline`, `symbol`, `semantic`, `context`, `graph`, `hydration`, `memory`, `metadata`, `expansion` and `target`. Allowed reasons are `database_error`, `database_timeout` and `search_timeout`. Extra fields and unknown pairs are discarded. The field is omitted when no safe pair remains.

At small `maxChars`, optional diagnostics including transport, issues, stages and timings can be omitted to preserve hits. An absent field gives no information about request success.
