---
section: Added
---
- **Rust API:** `ScTlsSession::key_exchange_fips_fallback()` says a session's `ClassicalOnly` came from a configured `PreferHybrid` that the FIPS guard lowered; `ScTlsReport` carries it as `key_exchange_fips_fallback` beside a note naming the configured policy, on every surface (#2871).
