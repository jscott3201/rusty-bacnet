---
section: Migration notes
---
- **PICS (Rust API, #2852, #3014):** code that builds a `Pics` by hand adds the fields `sc_ports` and `ip_ports`, both empty for a device without such ports.
