---
section: Added
---
- BACnet/SC port certificates: `ScNodeTlsConfig::with_port_certificates`
  checks certificates with the TLS library and yields a
  configuration only through the verdict; `FileScPortPersistence` stores an
  activated set, refusing a save it cannot make durable (any on Windows).
  Not yet called (#2852).
