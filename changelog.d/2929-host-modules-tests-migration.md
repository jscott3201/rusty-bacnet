---
section: Migration notes
---
- **Host module test hooks (Rust API, #2929):** a notification pool's
  `with_coordinator`, `close`, `join_next` and `admit_terminal` are
  `bacnet_server::test_support` functions (feature `test-support`), and
  `NodeServer::into_database` returns the server back, unchanged, when it is
  not on a node's seat.
