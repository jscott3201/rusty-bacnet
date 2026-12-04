---
section: Migration notes
---
- **BACnet/SC hub outcomes (Rust API, #2891):** `ScHubOutcomeCounts` is
  `#[non_exhaustive]`: outside `bacnet-transport`, read its fields or match
  it with `..`, rather than build it with a struct literal. A peer chain of
  more than 4 certificates is now refused; raise the limit with
  `with_peer_chain_limit` where a site needs a longer one.
