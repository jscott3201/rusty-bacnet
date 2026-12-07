---
section: Changed
---
- `bacnet-bip-core` gains a `bip6` module behind a new `alloc` feature: the
  B/IPv6 neighbour state (`Neighbours`, `ResolutionId`, `Action`, `Counters`,
  `OnLink`, `random_vmac`), which the B/IPv6 transport runs on, and a
  `test-support` feature for a host's tests. Not breaking for applications
  (#2995).
