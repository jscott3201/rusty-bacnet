---
section: Added
---
- **Rust API:** `bacnet-mstp-core` has `EchoFilter`, the MS/TP echo filter,
  with no allocator: the Tokio MS/TP transport and the simulator now run
  this one filter, so a port that hears its own frames is filtered by the
  same code in both (#2933).
