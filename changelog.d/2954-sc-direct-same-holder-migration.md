---
section: Migration notes
---
- **Direct BACnet/SC (#2954):** act only if a node renews its certificate
  while a peer still holds its old direct connection (it is refused until the
  peer drops that connection; keep retrying), or uses different certificates
  to dial and to accept (use one). See
  [who can replace a direct connection](docs/rust-api.md#direct-peer-membership-and-limits).
