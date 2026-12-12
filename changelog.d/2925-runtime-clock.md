---
section: Added
---
- `bacnet_transport::runtime_clock`: `now()` and `tokio_clock()`, the one reading of Tokio's clock
  that the stack's crates share, so a test on paused time steps every window they keep (#2925).
