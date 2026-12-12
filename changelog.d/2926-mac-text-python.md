---
section: Changed
---
- **Python API:** `BacnetNetworkRejectError.router` and `busy_router` write a
  router of the wrong length, or behind `transport="router"`, which names no
  link, as `0x` and hex, not colon hex or `ip:port`; `IAmArrival.link_source`
  writes a 3-octet MAC on SC as `0x` and hex (#2926).
