---
section: Migration notes
---
- **Intrinsic delays (Rust API, #2303):** pass your monotonic `now`
  (`bacnet_objects::event::Instant`, re-exported) to the intrinsic evaluation
  and tick and to the detectors. A custom `EventReporting` keeps its own due
  instant and returns it from `next_due`; a wrapper must forward `next_due`.
  Without one, the server serves a custom reporter's delay at its next
  whole-second sweep, as before.
