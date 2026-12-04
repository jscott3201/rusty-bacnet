---
section: Migration notes
---
- **BACnet/SC session report (Rust API, #2889):** call
  `bacnet_ops::sc_report::peer_sessions` where you called `hub_sessions`, and
  name `ScPeerSessionReport` where you named `ScHubSessionReport`; the
  arguments, fields and order are unchanged.
