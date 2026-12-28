---
section: Added
---
- `RequestLimits::again_keeping_path` (Rust): `again` for a write after the read
  that allows it. No other request under these limits goes to a network behind a
  router between the two (#3188).
