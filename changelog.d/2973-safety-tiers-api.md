---
section: Changed
---
- **Breaking (Rust API):** in bacnet-tool, `safety::Planned` has new fields
  `why` and `person_only`, and `safety::Preview` has `why` and `reverts`.
  `Preview::requests` says what a preview sends, and the new `safety::tiers`
  module what a write reaches and why it is above T1 (#2973).
