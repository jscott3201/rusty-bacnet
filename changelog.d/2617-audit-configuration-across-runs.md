---
section: Changed
---
- **Python API:** A `BACnetServer`'s or node's Audit configuration (recipient, Reporter settings, Audit Log parents, device bindings, sink) is no longer frozen by its first start: it persists across runs, may change between them, and is read when a start takes the objects (#2617).
