---
section: Migration notes
---
- **Managed COV (Rust API, #2965, #3188):** rename `ManagedCOVSubscription`,
  `ManagedCOVSubscriptionOptions` and `ManagedCOVSubscriptionEvent` to
  `ManagedCovSubscription`, `ManagedCovSubscriptionOptions` and
  `ManagedCovSubscriptionEvent`. `station()` gives an owned `Station`: drop
  the `.clone()`. To cancel, use the `Station` that `stop()` returns now,
  not one kept from before: a station named by its address may be renewed
  through another router since.
