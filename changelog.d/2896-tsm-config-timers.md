---
section: Removed
---
- **Breaking (Rust API):** `TsmConfig` loses `apdu_timeout_ms` and
  `apdu_retries`, which the transaction state machine never used: a request
  reads both from the client's configuration (#2896).
