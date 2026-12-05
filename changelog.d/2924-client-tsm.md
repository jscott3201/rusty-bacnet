---
section: Changed
---
- **Breaking (Rust API):** the `bacnet_client::tsm` module is private to
  the crate, and `Tsm`, `TsmConfig`, `TsmResponse` and `CompletionOutcome`
  with it; no public client API handed them out. `Tsm`'s own
  per-destination invoke-ID path is gone (#2924).
