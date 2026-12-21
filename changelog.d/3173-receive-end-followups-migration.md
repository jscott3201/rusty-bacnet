---
section: Migration notes
---
- **Receive end (Rust API, Python API, #3173):** After a link failure, `routing_table` returns `RoutingTableError::ReceiveEnded { end }` (Python `BacnetError`), not `ClientStopped` (Python `BacnetStateError`), which is now only for a stop. A source-audited request waiting for its turn gets `Error::ReceiveEnded { sent: false }`, not `RequestCutOff`.
