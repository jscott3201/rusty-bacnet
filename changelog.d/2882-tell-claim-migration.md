---
section: Migration notes
---
- **Claim of an object (Rust API, #2882):** `ChannelObject::set_protocol_revision`
  has no replacement you call: add the Channel to a database of the claim
  you want, or change the database's claim with
  `ObjectDatabase::set_protocol_revision`. A wrapper of your own forwards
  `check_claim(claimed)` and `tell_claim(claimed, token)` to the object it
  wraps, passing on the token it is handed. An object of your own that
  refuses a claim in `tell_claim` refuses the same claims in `check_claim`.
  An object taken out of a database keeps that database's claim, so a
  database claiming less refuses one that shows something newer: lower the
  first database's claim before taking it out.
