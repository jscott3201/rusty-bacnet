---
section: Migration notes
---
- **Managed COV station (Rust API, #3188):** `ManagedCovSubscription::station()`
  gives an owned `Station`, so drop the `.clone()`. Call it just before
  `stop()` and cancel to what it gives, rather than keeping what it gave when
  the subscription started: a station named by its address may be renewed
  through another router since.
