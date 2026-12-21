---
section: Migration notes
---
- **Receive end (Rust API, Python API, #3173):** `routing_table` returns `RoutingTableError::ReceiveEnded { end }` (Python `BacnetError`) where a link failure gave `ClientStopped` (Python `BacnetStateError`). `ClientStopped` is now only for a stop of the client, its node or its link.
