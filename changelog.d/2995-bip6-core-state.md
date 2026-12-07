---
section: Changed
---
- `bacnet-bip-core` gains a `bip6` module behind a new `alloc` feature: the
  B/IPv6 neighbour state (`Neighbours`, `ResolutionId`, `Action`, `Counters`,
  `OnLink`, `random_vmac`), which the B/IPv6 transport now runs on. Not
  breaking for applications (#2995).
