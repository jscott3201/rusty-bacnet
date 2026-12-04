---
section: Fixed
---
- The terminal UI's BACnet/SC Hub connection view no longer says TLS verified
  the hub's whole chain: it verified the leaf, and the certificates after it
  are listed as the hub sent them, labelled `sent` instead of `issuer` (#2883).
