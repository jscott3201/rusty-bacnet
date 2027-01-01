---
section: Added
---
- **Python API:** `BACnetNode` runs a full client and, with a Device, a full
  server on one link: `.bip`, `.ipv6`, `.sc`, `.mstp`, and `.router` on a
  `BACnetRouter`. It takes `BACnetServer`'s server keywords and defaults;
  `silent=True` gives a node with no Device (#2617, #3191).
