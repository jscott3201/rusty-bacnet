---
section: Security
---
- **Wire:** A station could have a router relay back a forged answer from a
  remote device. Routers, `BACnetRouter` included, now drop a frame whose
  source network lies behind another port, without a reject, and count it
  (`source_behind_other_port_drops`, in Python's `counters()` too) (#2837).
