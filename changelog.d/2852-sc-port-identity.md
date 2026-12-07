---
section: Changed
---
- **Breaking (Rust API):** The SC endpoint builder and the SC link specs
  refuse an identity unless every BACnet/SC port it declares carries the
  link's VMAC, and refuse a port declared VIRTUAL with a six-octet MAC,
  naming it. One rule picks those ports, `sc_link_ports` (#2852).
