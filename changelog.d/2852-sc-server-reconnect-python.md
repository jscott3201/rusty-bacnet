---
section: Added
---
- Python: `BACnetServer(transport="sc")` takes `reconnect`, an `ScReconnect`,
  and dials its hub again after a lost connection, as `BACnetClient` does.
  Without it the server still doesn't (#2852).
