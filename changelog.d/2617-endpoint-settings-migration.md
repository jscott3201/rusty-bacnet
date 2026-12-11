---
section: Migration notes
---
- **Endpoint settings (Rust API, #2617):** `client_timers(ms, n)`, `min_request_interval_ms(ms)` and
  `SessionConfig`'s timers are one `requests(RequestSettings::new()...)` on the node builder, and
  `SessionConfig::queue_capacity` and `accept_complex_ack_for_simple_services` its setters of those names.
  `SessionConfig::max_apdu_length` is `max_apdu_length(n)` on a silent client only: a node with a Device takes
  its identity's (`DeviceIdentity::with_max_apdu`).
