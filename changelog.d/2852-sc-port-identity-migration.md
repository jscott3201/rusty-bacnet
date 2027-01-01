---
section: Migration notes
---
- **BACnet/SC ports (Rust API, #2852):** declare an SC port with
  `NetworkPortEntry::sc` (or type 64 or SECURE_CONNECT, never VIRTUAL), each
  with the link's VMAC; build a port object with
  `NetworkPortObject::new_sc`, not `new_non_bip` with VIRTUAL, which stays
  VIRTUAL.
