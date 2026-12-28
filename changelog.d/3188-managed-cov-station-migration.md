---
section: Migration notes
---
- **Managed COV station (Rust API, #3188):** `ManagedCovSubscription::station()`
  gives an owned `Station`, so drop the `.clone()`. To cancel, use the
  `Station` that `stop()` returns now, rather than one kept from before: a
  station named by its address may be renewed through another router since.
