---
section: Added
---
- **Rust API:** each BACnet/SC TLS connection reports what it negotiated as
  an `ScTlsSession`: group, version, suite and the peer leaf's algorithms
  (not the path above it). A node reads `ScTransport::tls_session()`; a hub
  lists `ScHub::sessions()` and counts hybrid and classical clients (#2871).
