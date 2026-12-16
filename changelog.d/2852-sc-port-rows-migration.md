---
section: Migration notes
---
- **BACnet/SC port rows (Rust API, #2852):** `NetworkPortEntry` has an `sc`
  profile field (`None` on other ports; `NetworkPortEntry::sc` fills it), so
  struct literals name it. An identity or database with an SC port needs
  `with_device_uuid` (the SC server builder fills it from `device_uuid`).
