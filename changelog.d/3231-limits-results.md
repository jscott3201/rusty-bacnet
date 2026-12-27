---
section: Changed
---
- **Breaking (Rust API):** `RequestLimits::turn`, `slot` and `acquire` return a `Result`, whose error, `TogetherError`, says that nothing was sent (#3231). Outside `together` they never fail.
