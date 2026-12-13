---
section: Changed
---
- **Breaking (Rust API):** `snapshot::journal` no longer reports a Replace of a record pushed out of the buffer as damage: the family's applier decides. A version 5 Audit Log image may hold records whose numbers skip; versions 1 to 4 are unchanged (#2921).
