---
section: Migration notes
---
- **Client and server refusals (Python API, #2930):** a bad `broadcast_address` or B/IPv6 `interface` is a `ValueError` at construction, not a `RuntimeError` at start; bad MS/TP settings, SC heartbeats and VMAC lengths are refused there too. A missing or foreign link keyword is a `TypeError`. A TLS file `BACnetServer.start()` can't read raises when awaited.
