---
section: Added
---
- **Python API:** `sc_key_exchange=` on `BACnetClient` and `BACnetServer` (SC only; `None` is `prefer-hybrid`) and on `ScEndpoint`, `key_exchange=` on `ScHub`; a refused dial raises with `sc_key_exchange_failure`, and a refused reconnect's `ScEvent.key_exchange_failure` holds the same cause (#2871).
