---
section: Added
---
- **Python API:** `BacnetPagingError`, a `BacnetError` naming the `service`,
  for a device that breaks the rules of a paged read, so that reading on
  would repeat itself or never end; no call raises it yet (#2561).
