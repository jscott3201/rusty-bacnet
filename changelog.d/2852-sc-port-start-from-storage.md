---
section: Security
---
- **Breaking (Rust API):** a server's start puts in force what each
  BACnet/SC port's storage holds, checked by the TLS library, and refuses
  to start when that set is refused rather than fall back to the built
  certificates; it logs both sets' fingerprints when they differ (#2852).
