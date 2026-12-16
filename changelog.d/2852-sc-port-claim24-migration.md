---
section: Migration notes
---
- **Revision 24 on BACnet/SC (Rust API, #2852):** drop calls to the removed
  checks; the start makes them. To claim 24 give the server builder
  `sc_port_persistence` and `on_reinitialize`, and the link `reconnect`.
  `ScPortStatus::certificates` returns a `Result` that says why a link names
  none, and `ScPortStatus` and `ScPortSwap` have `signing_request`.
