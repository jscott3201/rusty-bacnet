---
section: Added
---
- **Python API:** `BACnetServer.sc` takes `failover_hub`, `connect_timeout_ms`
  and `reconnect`, an `ScReconnect`. With `reconnect` it dials its hub again
  after a lost connection, as `BACnetClient` does; without it, it still
  doesn't (#2852, #2930).
