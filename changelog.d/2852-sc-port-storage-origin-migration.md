---
section: Migration notes
---
- **SC port storage (Rust API, #2852):** `ScPortSnapshot::new` takes an
  `ScPortOrigin` first, and an `ScPortPersistence` of your own keeps
  `origin` with the rest. Once a change is activated, certificates changed in
  the configuration are ignored, with a warning at start, until the port's
  storage is cleared.
