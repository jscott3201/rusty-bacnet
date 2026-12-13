---
section: Migration notes
---
- **SC port links (Rust API, #2852):** a link that takes changes also
  implements `ScPortStatus::restore`, which builds on the stored set at
  start (with `ScNodeTlsConfig::restore_port_certificates` on rustls), and
  `certificates`, the set it was built with. Without them a stored set
  refuses the start and the start's storage save fails, so the port takes
  no changes.
