---
section: Added
---
- BACnet/SC port certificates: `ScNodeTlsConfig::with_port_certificates` and
  `port_certificate_verdict` check a written operational certificate and its
  issuers with the TLS library, and `FileScPortPersistence` stores an
  activated set. Nothing calls them yet (#2852).
