---
section: Changed
---
- **Breaking (Rust API):** bacnet-tool's `safety::Preview` has a `reverts`
  field, set by `plan::undo_preview`, and `Preview::requests` says what a
  preview sends; a revert's preview lists its writes newest first (#3050).
