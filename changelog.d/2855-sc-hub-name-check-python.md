---
section: Added
---
- **Python API:** `sc_hub_name_check` (`"required"` or `"off"`) and
  `sc_hub_key_pins` on `BACnetClient`, `BACnetServer` and `ScEndpoint`,
  refused off BACnet/SC; the TLS report carries `peer_name` and `key_pin`;
  `ScInspectedCertificate.spki_sha256` gives a certificate's key pin (#2855).
