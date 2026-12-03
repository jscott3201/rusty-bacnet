---
section: Added
---
- **PICS:** a BACnet/SC device declares, for its node and hub roles, the TLS
  suites, signature schemes and key exchanges it supports beyond the required
  profile, read back from its own TLS configuration
  (`ScNodeTlsConfig::algorithms()`, `PicsConfig::sc_tls`), with each policy (#2871).
