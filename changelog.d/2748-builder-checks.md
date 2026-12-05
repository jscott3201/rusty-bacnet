---
section: Changed
---
- **Breaking (Python API):** every `BACnetServer.add_*` builder refuses at the
  call a repeated identifier (once a silent replacement), a duplicate name
  (once a `start()` error) and instance 4194303, and an Analog Input a
  non-finite value (#2711, #2748).
