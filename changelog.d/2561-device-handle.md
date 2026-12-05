---
section: Added
---
- **Python API:** `await client.device(target)` gives a `Device` handle by
  address, instance or discovery row (a bare `"5"` is instance 5; MS/TP
  station 5 is `"mstp:5"`), with `read`, `read_many`, `read_object`, `write`,
  `preview_write`, `relinquish`, `priority_array`, `objects` and `summary`
  (#2561).
