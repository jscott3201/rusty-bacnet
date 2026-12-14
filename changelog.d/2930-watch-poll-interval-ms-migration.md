---
section: Migration notes
---
- **Watch poll interval (Python API, #2930):**
  `BACnetClient(watch_poll_interval=2.5)` is
  `BACnetClient(watch_poll_interval_ms=2500)`, an int, and
  `client.watch_poll_interval` (a float of seconds) is
  `client.watch_poll_interval_ms`. The old keyword raises
  TypeError and the old attribute AttributeError.
