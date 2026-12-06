---
section: Changed
---
- **Breaking (Rust API):** `bacnet_tool::safety::Planned` and `Preview` carry
  `why`, the reason a change is above T1, and the new `safety::tiers` module
  gives the reach of a write by object type and property (`reach`), and
  whether the object type decides it (`by_type`) (#2973).
