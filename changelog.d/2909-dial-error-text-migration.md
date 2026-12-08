---
section: Migration notes
---
- **BACnet/SC NAK reason (Rust API, #2909):** `ScConnectError::HandshakeNak`'s
  `error_details` is the hub's text escaped (a quote, apostrophe, backslash or
  any character outside printable ASCII) and cut at 256 characters; code that
  compares it with a hub's text should compare with that form.
