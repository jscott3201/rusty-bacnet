---
section: Added
---
- **Rust API:** A full discovery table can be told from a silent device:
  `OpsError::NoRoomForRoute` for a routed address,
  `bacnet_ops::Client::answer_dropped_recently`, and `device_table_drops` on
  both clients, which counts the I-Ams dropped for want of room (#3248,
  #3253).
