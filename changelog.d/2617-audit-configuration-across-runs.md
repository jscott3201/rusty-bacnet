---
section: Changed
---
- **Python API:** A `BACnetServer`'s Audit configuration (recipient, Reporter
  settings, Audit Log parents, device bindings, sink) may change between runs:
  each start reads it, where the first start froze it (#2617).
