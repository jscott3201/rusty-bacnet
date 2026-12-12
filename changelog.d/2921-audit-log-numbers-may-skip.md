---
section: Changed
---
- **Breaking (Rust API):** an Audit Log image may hold records whose numbers skip, so `snapshot::audit_log` decodes and encodes one; the numbers must still rise. `snapshot::journal` no longer reports a Replace of a record pushed out of the buffer as damage: the applier decides (#2921).
