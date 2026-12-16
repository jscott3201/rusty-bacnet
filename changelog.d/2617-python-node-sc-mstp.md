---
section: Added
---
- **Python API:** `BACnetNode.sc(...)` and `BACnetNode.mstp(...)` run a node on a BACnet/SC hub connection or an MS/TP serial port, with unprefixed link keywords, its settings checked before the link opens. `max_apdu` left out is the link's own limit on every constructor (#2617).
