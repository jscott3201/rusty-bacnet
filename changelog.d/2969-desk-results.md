---
section: Changed
---
- **Breaking (Rust API):** in `bacnet-tool`, `desk::Sent` gains `audit`, why its outcome isn't in the audit log, and
  `Desk::revert` returns `Undone` rows instead of pairs; `bacnet_mcp::attach::DeskJob::run` returns `Sent` rows
  (#2969).
