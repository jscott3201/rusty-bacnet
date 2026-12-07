---
section: Changed
---
- **Breaking (Rust API):** `BACnetObject::tell_claim` gives any object the
  claimed Protocol_Revision, and the database calls it, so a wrapped
  Schedule or Channel keeps in step with the claim; a wrapper forwards it.
  `ChannelObject::set_protocol_revision` is removed (#2882).
