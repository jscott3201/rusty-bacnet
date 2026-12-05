---
section: Added
---
- **Python API:** `Device.relinquish(object, priority)` releases one command
  slot and returns the slots read back (`BacnetReadBackError` if that read
  fails: don't resend); `Device.priority_array(object)` reads them as a
  `PriorityView` of `Value`s, or raises `BacnetNoPriorityArrayError` (#2561).
