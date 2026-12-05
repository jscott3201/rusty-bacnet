---
section: Added
---
- **Rust API:** `ScTlsSession::peer_signature_scheme()` reports the scheme
  the peer signed its BACnet/SC TLS handshake with, noted on both sides
  once the TLS library has verified that signature; `None` on a resumed
  session (#2904).
