---
section: Changed
---
- **Python API:** A `BACnetServer`'s or node's Audit configuration (recipient, Reporter settings, Audit Log parents, device bindings) is no longer frozen by its first start: it stays in force for each later start and may change between runs (#2617).
