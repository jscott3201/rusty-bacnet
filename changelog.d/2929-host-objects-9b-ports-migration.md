---
section: Migration notes
---
- **Network Ports (Rust API, #2929):** `ObjectDatabase`'s Network Port
  `*_internal` methods (`configured_`, `reserve_` and `publish_` for B/IP
  and B/IPv6, `registered_port`, `network_number`,
  `set_network_port_activation`, `set_network_port_multicast`) are methods
  of `bacnet_objects::host::NetworkPorts`, and `DeviceIdentity`'s of
  `IdentityRegistration`, without the suffix; import the trait.
  `withdraw_network_port_internal` is crate-private.
