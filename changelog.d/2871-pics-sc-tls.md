---
section: Added
---
- **PICS:** a BACnet/SC device declares the TLS suites, signature schemes and
  key exchanges it supports beyond the required profile, read back from its
  own TLS configuration (`ScNodeTlsConfig::algorithms()`, `PicsConfig::sc_tls`),
  with its key-exchange policy (#2871).
