---
section: Security
---
- **Breaking (Rust API):** a server's start puts in force what an
  activation saved for each BACnet/SC port, checked by the TLS library,
  and refuses to start when that set is refused rather than fall back to
  the built one; it logs both sets' fingerprints when they differ (#2852).
