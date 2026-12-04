---
section: Migration notes
---
- **BACnet/SC peer chain limit (Rust and Python API, #2891):**
  `ScHubOutcomeCounts` is `#[non_exhaustive]`: outside `bacnet-transport`,
  read its fields or match it with `..`, not a struct literal. A peer chain
  of more than 4 certificates is now refused; raise the limit with
  `with_peer_chain_limit` where a site needs a longer one. A refused dial's
  `ScUntrustedPeerInfo` (Python `sc_untrusted_peer`) keeps at most limit + 1
  of the certificates; the error still names the true count.
