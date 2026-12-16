---
section: Migration notes
---
- **Device and Reporter accessors (Rust API, #2929):**
  `BACnetObject::device_authority_internal` is `device_authority`; a type
  that overrides it or calls it renames it. `audit_reporter` and
  `audit_reporter_mut` keep their names.
