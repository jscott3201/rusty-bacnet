---
section: Changed
---
- **Breaking (Rust API):** `RequestLimits::turn` returns a `Result`, whose error, `TogetherError`, says that nothing was sent (#3231). Outside `together` it never fails.
