---
section: Migration notes
---
- **Request settings (Rust API, #2928):** replace `apdu_timeout_ms`,
  `apdu_retries`, `apdu_segment_timeout_ms` and `min_request_interval_ms` in
  a `ClientConfig` literal with `requests:
  RequestSettings::new().with_apdu_timeout(Duration::from_secs(3))` and the
  other `with_*` setters, which an endpoint node takes through
  `NodeBuilder::requests` (#2617); `MAX_MIN_REQUEST_INTERVAL_MS` is
  `RequestSettings::MAX_MIN_REQUEST_INTERVAL`. The client and server
  builders' setters are unchanged.
