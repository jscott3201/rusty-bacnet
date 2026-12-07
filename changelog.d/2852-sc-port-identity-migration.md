---
section: Migration notes
---
- **BACnet/SC ports (Rust API, #2852):** declare an SC port with
  `DeviceIdentity::with_sc_port` or `NetworkPortEntry::sc`; an entry built by
  hand takes `SC_PROPRIETARY_NETWORK_TYPE` or SECURE_CONNECT and a six-octet
  VMAC, never VIRTUAL, and every SC port must carry the link's VMAC.
  `LinkNode::with_port_macs` is now `with_sc_port_macs`, given the MACs of the
  ports `sc_link_ports` picks. Peers read Network_Type 64 where they read 7.
