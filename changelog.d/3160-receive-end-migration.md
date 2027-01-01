---
section: Migration notes
---
- **Receive end (Rust API, Python API, #3160, #3173):** when a client's link
  fails under it, its requests end at once with `Error::ReceiveEnded`
  (Python `BacnetError`), where they got a cut-off, the link's refusal or a
  timeout; `routing_table` gives `RoutingTableError::ReceiveEnded`, not
  `ClientStopped` (Python `BacnetStateError`). `sent: true` in it means the
  outcome is unknown: read a write back. Watch `receive_ended()` and open
  the link again with a new client.
