---
section: Migration notes
---
- **Test hooks (Rust API, #2924):** a test that calls
  `ReinitializeContext::run_after_reply_for_test` or
  `ObjectDatabase::lighting_blink_count_internal` turns on `test-support`
  for `bacnet-server` or `bacnet-objects` in its dev-dependencies.
