---
section: Security
---
- **Breaking (Rust API):** BACnet/SC errors hold nothing raw or unbounded
  from a peer: TLS refusals, a hub's NAK reason and close reasons are escaped
  and cut, and a name refusal lists 3 of the certificate's names in place of
  all of them; the CLI prints errors escaped (#2909).
