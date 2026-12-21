---
section: Changed
---
- **Breaking (Rust API, Python API):** After a client's receive side ends while nobody asked, a routing-table query ends with `RoutingTableError::ReceiveEnded` (Python `BacnetError`), and a source-audited request waiting for its turn with `Error::ReceiveEnded` (#3173).
