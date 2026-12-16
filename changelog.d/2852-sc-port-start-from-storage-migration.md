---
section: Migration notes
---
- **SC port links (Rust API, #2852):** a link that takes changes also
  implements `ScPortStatus::restore`, which builds on the stored set at
  start (`ScNodeTlsConfig::restore_port_certificates` on rustls), and
  `certificates`, the set it was built with; else a stored set refuses
  the start. After an activation, a link rebuilt without direct initiate
  or accept refuses the start until storage is cleared: turn the enable
  off first.
