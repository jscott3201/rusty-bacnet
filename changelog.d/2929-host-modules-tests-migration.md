---
section: Migration notes
---
- **Host module test hooks (Rust API, #2929):** a notification pool's
  `with_coordinator`, `close`, `join_next` and `admit_terminal` are
  `bacnet_server::test_support`'s `notification_pool`,
  `close_notifications`, `join_notification_worker` and
  `admit_notification_answer` (feature `test-support`).
  `__endpoint_into_database` is `NodeServer::into_database`, which hands the
  server back when it is not on a node's seat.
