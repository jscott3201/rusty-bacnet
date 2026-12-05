---
section: Changed
---
- **Breaking (Rust API):** `bacnet-ops` watches points by address:
  `Client::watch` streams `Update`s, each with one `State` and its reason, for
  `Device::point` points, naming their device by a `watch::Binding`; the hub
  moves to `watch::hub`; only a confirmed move ends a point (#2560, #2795,
  #2812).
