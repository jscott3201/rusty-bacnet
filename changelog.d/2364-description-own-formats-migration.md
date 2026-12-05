---
section: Migration notes
---
- **Snapshot formats (Rust API, #2364):** `NotificationClassSnapshot`,
  `ForwarderSnapshot` and `AccessRightsSnapshot` gain a `description` field,
  and the logs keep one too. A file holding one is log schema version 3,
  `RBNNCL02`, `RBNFWD02` or `RBNACR02`, which older builds refuse; files
  without one keep their octets.
