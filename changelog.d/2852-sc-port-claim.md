---
section: Changed
---
- **Breaking (Rust API):** A device with a BACnet/SC port needs a Device_UUID
  equal to its link's, and server and endpoint starts hold the Network Port
  objects of a database the application supplies to the SC rules (#2852).
