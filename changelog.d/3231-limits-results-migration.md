---
section: Migration notes
---
- **Request limits (Rust API, #3231):** `RequestLimits::turn`, `slot` and `acquire` return `Result<_, TogetherError>`: add `?`, which converts into `OpsError` and the low-level `Error`, or `unwrap()` where the code never runs inside `together`. Calls through `Device`, `Client` and `Reader` don't change.
