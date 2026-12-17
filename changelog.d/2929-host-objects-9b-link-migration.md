---
section: Migration notes
---
- **Links and server host (Rust API, #2929):**
  `TransportPort::retain_network_port_lease_internal` and `NetworkLayer`'s
  are `retain_network_port_lease`; a transport that forwards it renames it.
  `bacnet_server::host`'s traits are sealed. `AuditReporterStatus`'s
  changing methods are methods of `bacnet_objects::host::AuditStatusUpdates`;
  import it. `network_number::DelayedAnswer` is crate-private.
