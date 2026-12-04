---
section: Migration notes
---
- **BACnet/SC hub outcomes (Rust API, #2891):** code that builds
  `ScHubOutcomeCounts` with a struct literal, or destructures one without `..`,
  adds `peer_chain_refusals` (`..Default::default()` covers it). A peer chain
  of more than 4 certificates is now refused; raise the limit with
  `with_peer_chain_limit` where a site needs a longer one.
