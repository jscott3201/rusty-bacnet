---
section: Migration notes
---
- **BACnet/SC status (Rust API, #2871):** code that builds `ScHubStatus` or
  `ScHubOutcomeCounts` with a struct literal, or destructures one without
  `..`, adds the new key-exchange fields (`..Default::default()` covers the
  counts). A node that must reach a hub or middlebox that mishandles the
  larger first TLS message sets `ScKeyExchangePolicy::ClassicalOnly`.
