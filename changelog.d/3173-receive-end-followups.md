---
section: Changed
---
- **Breaking (Rust API, Python API):** After a client's receive side ends while nobody asked, a routing-table query ends with `RoutingTableError::ReceiveEnded` (Python `BacnetError`), not `ClientStopped`, as its requests name the end (#3173).
