---
section: Changed
---
- **Breaking (Rust API):** `bacnet_tool::safety::Planned` and `Preview` carry
  `why`, the reason a change is above T1; the new `safety::tiers` module
  gives a write's reach (`reach`), whether its object type decides it
  (`by_type`) and whether it redirects writes (`redirects`) (#2973).
