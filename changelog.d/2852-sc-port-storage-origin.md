---
section: Security
---
- **Breaking (Rust API):** a BACnet/SC port's record marks its certificates
  and its settings apart by who gave them (`certificates_origin`,
  `settings_origin`). What a start saved gives way to the configuration, so a
  CA taken out of it is no longer trusted (#2852).
