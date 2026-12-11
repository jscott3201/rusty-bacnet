---
section: Migration notes
---
- **Endpoint session (Rust API, #2617):** `EndpointSession::new(t, role, config)` is `Node::builder(Prebuilt::new(t))`,
  `SessionConfig`'s fields its `queue_capacity`, `requests` and `max_apdu_length`, and `with_server`,
  `with_database`, `with_registered_network_port`, `with_device_storage_path` and `with_source_audit_*` the builder's
  setters of those names. `build_session_wrapped(f)` is `map_transport(f)`, before `server`.
