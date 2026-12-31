---
section: Security
---
- **Breaking (MCP):** `bacnet_revert` sent any revert unasked. A revert now counts as the
  write that puts the old value back: it takes that write's tier, or a plan
  grant that covers it; the client confirms T1 ones, and the rest are left for
  a person, listed in `skipped` (#2968, #2973).
