---
section: Changed
---
- **Breaking (Rust API):** `bacnet_server::handlers` loses its ReadProperty,
  ReadPropertyMultiple, WriteProperty, WritePropertyMultiple and Who-Has
  handlers, and `ReadPropertyMultipleBudget` moves to
  `bacnet_device_core::read`: the server runs these services on
  `bacnet-device-core` (#2178).
