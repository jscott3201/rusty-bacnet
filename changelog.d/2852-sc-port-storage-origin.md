---
section: Security
---
- **Breaking (Rust API):** a BACnet/SC port's stored record says whether a
  change put it there (`ScPortSnapshot::origin`, `ScPortOrigin`). One that a
  start saved gives way to a changed configuration, so a CA taken out of it
  is no longer trusted (#2852).
