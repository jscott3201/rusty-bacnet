---
section: Migration notes
---
- **bacnet-tool previews (Rust API, #2973, #3050, #3117):** a
  `safety::Planned` built by hand sets `why` (the reason the change is above
  T1) and `person_only` (why only a person may send it), and a
  `safety::Preview` sets `why` and `reverts: false`; `None` where there is
  no reason. Only `plan::undo_preview` makes a revert's preview, whose
  writes the desk's revert sends one WriteProperty each, newest first.
