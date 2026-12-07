---
section: Migration notes
---
- **Claim of an object (Rust API, #2882):** in place of
  `ChannelObject::set_protocol_revision`, add the Channel to a database of
  the claim you want, or call `ObjectDatabase::set_protocol_revision`. A
  wrapper forwards `check_claim(claimed)` and `tell_claim(claimed, token)`,
  passing on the token; an object of your own refuses the same claims in
  both. An object taken out of a database keeps its claim, so one claiming
  less may refuse it: lower the first database's claim before moving it.
