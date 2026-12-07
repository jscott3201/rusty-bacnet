---
section: Changed
---
- **Breaking (Rust API):** `BACnetObject::tell_claim` takes a `ClaimToken`
  only the database makes, so nothing else puts an object out of step with
  the claim; `check_claim` asks an object, as `check_addable` now does.
  Wrappers forward both. `ChannelObject::set_protocol_revision` is removed
  (#2882).
