---
section: Changed
---
- **Breaking (Rust API):** `bacnet_tool::safety::Planned` and `Preview` carry
  `why`, the reason a change is above T1, and the new `safety::tiers` module
  gives the tier of a write with no priority by object type and property
  (#2973).
