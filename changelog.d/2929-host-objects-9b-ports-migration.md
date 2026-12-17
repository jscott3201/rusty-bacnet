---
section: Migration notes
---
- **Network Ports (Rust API, #2929):** `ObjectDatabase`'s Network Port and
  BACnet/SC `*_internal` methods are methods of the `bacnet_objects::host`
  traits `NetworkPorts`, `ScPortPublication`, `ScPortStartup`,
  `ScPortChangeSteps`, `ScCertificateFileSteps` and `ScPortReads`, and
  `DeviceIdentity`'s of `IdentityRegistration`, without the suffix; import
  the trait. `withdraw_network_port_internal` is crate-private, as
  `withdraw_network_port`.
