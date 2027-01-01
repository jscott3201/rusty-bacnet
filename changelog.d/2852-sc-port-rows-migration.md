---
section: Migration notes
---
- **BACnet/SC port rows (Rust API, #2852):** `NetworkPortEntry` has an `sc`
  field, an SC port's profile (`None` on other ports; `NetworkPortEntry::sc`
  fills it), so a struct literal names it. An identity or database with an
  SC port needs `with_device_uuid` (the SC server builder fills it from its
  `device_uuid`).
