---
section: Migration notes
---
- **Watch lifetime (Python API, #2930):** `BACnetClient(watch_lifetime=300)`
  is `BACnetClient(watch_lifetime_ms=300_000)`, and `client.watch_lifetime` is
  `client.watch_lifetime_ms`; multiply seconds by 1000. The old keyword raises
  TypeError and the old attribute AttributeError.
