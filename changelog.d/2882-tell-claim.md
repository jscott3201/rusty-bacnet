---
section: Changed
---
- **Breaking (Rust API):** `ChannelObject::set_protocol_revision` is
  removed: the database an object is added to tells it its claim, through
  the new `BACnetObject::tell_claim`, whose `ClaimToken` only a database
  makes. The new `check_claim` asks an object, as `check_addable` does
  (#2882).
