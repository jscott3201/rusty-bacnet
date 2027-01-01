---
section: Added
---
- **Rust API:** a BACnet/SC port activation saves what it puts into effect
  to the server builder's `sc_port_persistence`, an `ScPortPersistence`,
  before the swap and puts it back on a refusal; a port takes changes only
  with that storage (#2852).
