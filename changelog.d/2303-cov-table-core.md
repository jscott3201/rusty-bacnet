---
section: Changed
---
- **Breaking (Rust API):** the COV subscription table, SubscribeCOV and
  SubscribeCOVProperty move into `bacnet-device-core`'s `cov` module, on
  `bacnet-time`, with `cov::evaluate` deciding what a change reports, so
  firmware can keep subscriptions; `bacnet-server` runs on it (#2303).
