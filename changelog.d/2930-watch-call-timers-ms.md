---
section: Changed
---
- **Breaking (Python API):** `Device.watch` takes `lifetime_ms` and
  `poll_interval_ms` ints, checked as the client's watch defaults are, and a
  `Watch` reports `.lifetime_ms` and `.poll_interval_ms` (#2930).
