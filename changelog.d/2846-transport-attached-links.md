---
section: Added
---
- **Rust API:** `TransportPort::attached_data_links` names the data links of
  a router's ports on its application port, so a device hosted on a router
  with a BACnet/SC port is held to that link's Protocol_Revision limit; a
  transport wrapper forwards it (#2846).
