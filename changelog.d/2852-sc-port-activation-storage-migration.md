---
section: Migration notes
---
- **SC port links (Rust API, #2852):** a link that took changes through
  `ScPortStatus::activate` implements `prepare`, which checks and builds
  with no guard held, and returns an `ScPortSwap` the server swaps in under
  its guard; `check` then defaults to `prepare` with what it builds
  dropped, so a link need not implement both. A server whose SC ports
  should take changes also needs `sc_port_persistence(...)` on its
  builder.
