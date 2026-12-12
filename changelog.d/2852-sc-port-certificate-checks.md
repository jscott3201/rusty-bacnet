---
section: Added
---
- BACnet/SC port certificates: `ScNodeTlsConfig::with_port_certificates`
  checks a written operational certificate and its issuers with the TLS
  library and yields a configuration only through the verdict;
  `FileScPortPersistence` stores an activated set. Nothing calls them yet
  (#2852).
