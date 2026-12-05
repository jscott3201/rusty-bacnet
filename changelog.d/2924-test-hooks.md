---
section: Changed
---
- **Breaking (Rust API):** `ReinitializeContext::run_after_reply_for_test`
  and `ObjectDatabase::lighting_blink_count_internal`, hidden test hooks,
  are built only with each crate's `test-support` feature (#2924).
