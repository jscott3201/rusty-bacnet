---
section: Changed
---
- A durable log whose stored snapshot holds an invalid Start_Time, Stop_Time
  or reference now fails to open as damaged persisted state (`BacnetError` in
  Python) rather than VALUE_OUT_OF_RANGE (`BacnetProtocolError`) (#2047).
