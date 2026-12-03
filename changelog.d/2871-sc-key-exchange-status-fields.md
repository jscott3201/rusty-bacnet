---
section: Changed
---
- **Breaking (Rust API):** `ScHubStatus` gains `key_exchange_policy` and
  `key_exchange_fips_fallback`, and `ScHubOutcomeCounts` gains
  `key_exchange_refusals`. Library builds no longer compile TLS 1.2 into
  tokio-rustls; BACnet/SC was already TLS 1.3 only (#2871).
