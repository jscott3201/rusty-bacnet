---
section: Changed
---
- **Breaking (Rust API):** `ScHubOutcomeCounts` gains `peer_chain_refusals`
  and becomes `#[non_exhaustive]`, so the hub's next counters are not
  breaking changes; `ScCertificateRejection` gains `TooManyCertificates`,
  which names the count and the limit (#2891).
