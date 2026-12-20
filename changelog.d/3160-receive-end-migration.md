---
section: Migration notes
---
- **Receive end (Rust API, Python API, #3160):** When a client's link fails under it, its requests now end at once with `Error::ReceiveEnded { sent }` (Python `BacnetError`), where they got a cut-off, the link's refusal or a timeout. `sent: true` means the outcome is unknown: read a write back. Watch `receive_ended()` and open the link again with a new client. The managed COV helper now also ends on `stop()`, with `ManagedCovSubscriptionEvent::ReceiveEnded`.
