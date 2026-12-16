---
section: Migration notes
---
- **SC port storage (Rust API, #2852):** `ScPortSnapshot::new` takes an
  `ScPortOrigin` before the certificates and one before the two settings, and
  an `ScPortPersistence` of your own keeps both. Once a certificate is
  activated, those changed in the configuration are ignored, with a warning at
  start, until the port's storage is cleared; the settings go the same way on
  their own.
