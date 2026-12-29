---
section: Changed
---
- **Breaking (Rust API):** `ManagedCovSubscriptionOptions` takes `RenewalTurns`
  in place of a semaphore. A renewal whose turn doesn't come within its
  subscription's lifetime isn't sent, and `RequestLimits::gate` is gone (#3241).
