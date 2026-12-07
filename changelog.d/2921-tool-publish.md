---
section: Changed
---
- **Breaking (Rust API):** `bacnet_tool::safety::file::publish` takes no temporary path: it names its
  temporary file itself, as `bacnet_types::durable` does (#2921).
