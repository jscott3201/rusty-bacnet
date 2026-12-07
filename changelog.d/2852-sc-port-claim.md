---
section: Changed
---
- **Breaking (Rust API):** A database holding a BACnet/SC port refuses
  protocol revision 24 on any link, a device with one needs a Device_UUID
  equal to its link's, and server and endpoint starts hold the Network Port
  objects of a database the application supplies to the SC rules (#2852).
