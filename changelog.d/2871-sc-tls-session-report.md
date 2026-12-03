---
section: Added
---
- **Rust API:** every BACnet/SC TLS connection reports what it negotiated as
  an `ScTlsSession`: group, version, suite and the peer leaf's algorithms.
  A node reads `ScTransport::tls_session()`; a hub lists `ScHub::sessions()`
  and counts hybrid and classical clients in its status (#2871).
