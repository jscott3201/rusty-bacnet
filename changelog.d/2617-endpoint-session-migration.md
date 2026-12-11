---
section: Migration notes
---
- **Endpoint session (Rust API, #2617):** `EndpointSession::new(t, role, config)` is
  `Node::builder(Prebuilt::new(t))`. `with_server`, `with_database`, `with_registered_network_port`,
  `with_device_storage_path` and `with_source_audit_*`, called after `build_session()`, are the node builder's
  setters without `with_`, called before `build()`. `build_session_wrapped(f)` and
  `connect_hub_session_wrapped(hubs, f)` are `map_transport(f)`, before `server(..)`.
