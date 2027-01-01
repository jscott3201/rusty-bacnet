---
section: Migration notes
---
- **Router port errors (Python API, #2875):** a send through a router to a
  port that is down raised `BacnetStateError` and now raises
  `BacnetTransportError`. Neither class derives from the other, so change an
  `except BacnetStateError` around such a send to catch
  `BacnetTransportError`, or `BacnetError`.
