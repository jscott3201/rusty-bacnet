---
section: Migration notes
---
- **SC port storage (Rust API, #2852):** with more than one BACnet/SC port,
  keep `FileScPortPersistence::new`'s path for the port whose state the
  file holds and give each other port `with_port(port, path)`. Otherwise
  the start refuses the other port, saying its storage could not be read
  and naming `with_port`.
