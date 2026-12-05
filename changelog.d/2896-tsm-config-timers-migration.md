---
section: Migration notes
---
- **TsmConfig (Rust API, #2896):** drop `apdu_timeout_ms` and `apdu_retries`
  from a `TsmConfig` you build. A client's APDU timeout and retries are its
  `ClientConfig`'s, and `BACnetClient::apdu_timeout` and `apdu_retries` read
  them.
