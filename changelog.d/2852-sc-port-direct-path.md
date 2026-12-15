---
section: Added
---
- BACnet/SC direct connections can run through the port's TLS
  configuration (`with_direct_port_tls`, `DirectAcceptConfig::for_port`):
  such a link runs the stored set from its first dial or accept and takes
  certificate and direct-connect changes (#2852).
