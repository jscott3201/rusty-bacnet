---
section: Migration notes
---
- **Claim of a wrapped object (Rust API, #2882):** call
  `BACnetObject::tell_claim(claimed)` where you called
  `ChannelObject::set_protocol_revision`; it returns a `RevisionError`. A
  wrapper of your own forwards `tell_claim` to the object it wraps, and an
  object moved from a database of another claim is told the new one before
  it is added.
