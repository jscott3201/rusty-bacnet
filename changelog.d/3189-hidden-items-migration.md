---
section: Migration notes
---
- **Hidden items (Rust API, #3189):** `durable::{lock_unsupported,
  link_unsupported, open_as_itself}` and `RequestSettings`'
  `segment_timeout_is_set` and `without_segment_timeout` are functions of
  `bacnet_types::host`; `publish_synced_by` needs `test-support`. Write
  through `bacnet_tool::safety::desk`, not `Ledger::begin`, `covered` or
  `finish`, and read `Planned::notes`, not `RESIZE` or `UNDECODED`.
