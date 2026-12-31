---
section: Added
---
- **Rust API:** `bacnet-ops` replaces the certificates of a BACnet/SC port on
  another device in three calls: stage, validate and activate. A certificate
  that isn't the slot's, or that the client can't send, is refused before
  anything is sent (#2852).
