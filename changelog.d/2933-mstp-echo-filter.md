---
section: Added
---
- **Rust API:** `bacnet-mstp-core` has `EchoFilter`, which drops the frames an
  MS/TP port hears of its own, without an allocator. The Tokio MS/TP transport
  runs it too (#2933).
