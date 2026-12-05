---
section: Migration notes
---
- **Python API (#2711, #2748).** Register each object once: every
  `BACnetServer` `add_*` builder raises at the call, `ValueError` for a
  repeated identifier (which used to replace the earlier object) or a
  duplicate name (which `start()` raised), `BacnetError` for instance 4194303
  and `BacnetProtocolError` for a non-finite Analog Input value. There is no
  removal call before start: build the server again to change one.
