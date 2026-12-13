---
section: Migration notes
---
- **SC port links (Rust API, #2852):** a link that takes changes also
  implements `ScPortStatus::restore`, which builds on the stored set at
  start (with `ScNodeTlsConfig::restore_port_certificates` on rustls), and
  `certificates`, the set it was built with; without them a stored set
  refuses the start. Once a start has saved the built set, a link rebuilt
  without direct initiate or accept refuses the start until the port's
  storage is cleared: turn the enable off through the port first.
