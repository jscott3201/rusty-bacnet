---
section: Added
---
- **Python API:** `sc_authentication=` on `BACnetClient`, `BACnetServer` and
  `ScEndpoint` and `authentication=` on `ScHub`; a bad name or a pairing
  without `"hybrid-required"` raises `ValueError`. Peer info, the `tls` dict
  and hub status report the policy and `authentication_refusals` (#2872).
