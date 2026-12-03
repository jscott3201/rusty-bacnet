---
section: Added
---
- **Rust API:** `ScKeyExchangePolicy` (`PreferHybrid` by default,
  `ClassicalOnly`, `HybridRequired`) with `with_key_exchange_policy` on
  `ScNodeTlsConfig` and `ScHubTlsConfig`. Link and hub status report the
  policy and group, and a refusal is `ScTlsFailure::KeyExchange` (#2871).
