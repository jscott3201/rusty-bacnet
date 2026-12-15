---
section: Migration notes
---
- **Host modules (Rust API, #2929):** code that reached into hidden items
  imports them from `bacnet_server::host` or `bacnet_endpoint_core::host`;
  the `__endpoint_*` methods, seat fields and ingress methods are methods of
  its traits (`NodeServer`, `NodeSeatedServerBuilder`, `SeatParts`,
  `NodeIngress`, `LeaseHolds`), and `ServerConfig::accepted_reinitialize_audit`
  became `NodeSeatedServerBuilder::on_accepted_reinitialize`.
