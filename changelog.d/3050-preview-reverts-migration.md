---
section: Migration notes
---
- **Preview (Rust API, #3050):** a `bacnet_tool::safety::Preview` built by
  hand sets `reverts: false`; only `plan::undo_preview` makes a revert's
  preview, whose writes the desk's revert sends one WriteProperty each,
  newest first.
