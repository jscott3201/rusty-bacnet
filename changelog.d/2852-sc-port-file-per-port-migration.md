---
section: Migration notes
---
- **SC port storage (Rust API, #2852):** a `FileScPortPersistence` given to
  a device with more than one BACnet/SC port needs
  `with_port(port, path)` for each port after the first; without it the
  second port's load and save are refused.
