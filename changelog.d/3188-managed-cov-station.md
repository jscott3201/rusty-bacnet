---
section: Changed
---
- **Breaking (Rust API):** `ManagedCovSubscription::station()` returns a
  `Station` instead of a `&Station`: the station with the way the last
  request went, which a renewal can change. `stop()` returns it too, for the
  cancel (#3188).
