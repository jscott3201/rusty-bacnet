---
section: Migration notes
---
- **Router core link source (Rust API, #2851):** match
  `bacnet_router_core::router::Discard::LinkSourceLength { length }` where you
  matched `SourceTooLong`. It now also comes with `length` 0, for a frame from
  an empty link source, which the router and node used to admit.
