---
section: Changed
---
- **Breaking (Rust API):** The database gives each object its claimed
  Protocol_Revision through `BACnetObject::tell_claim`, which takes a
  `ClaimToken` only the database can make, so a wrapped Schedule or Channel
  keeps in step with the claim and nothing else can put an object out of
  step with it. `BACnetObject::check_claim` asks an object whether it would
  take a claim, and `ObjectDatabase::check_addable` asks it too. A wrapper
  forwards both. `ChannelObject::set_protocol_revision` is removed (#2882).
