---
section: Migration notes
---
- **Client and server refusals (Python API, #2930):** now at construction, not at start: a bad `broadcast_address` or B/IPv6 `interface` (`ValueError`, was `RuntimeError`), an SC heartbeat out of range or a zero or broadcast VMAC (`ValueError`, was `BacnetError`), bad MS/TP settings and VMAC lengths. A missing or foreign link keyword is a `TypeError`. A TLS file or serial port `BACnetServer.start()` can't open raises when awaited.
