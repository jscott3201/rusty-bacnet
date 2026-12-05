---
section: Migration notes
---
- **Test hooks (Rust API, #2924):** a test that calls
  `ReinitializeContext::run_after_reply_for_test` turns on `bacnet-server`'s
  `test-support` feature in its dev-dependencies.
