---
section: Security
---
- **Breaking (CLI):** One-shot `write` and `writem` sent with no tier, ledger
  or audit record. They now run on a profile (`--profile NAME`) through the
  TUI's planner: the TUI lists and reverts them, and T2 and T3 need a typed
  confirmation or `--accept-tier` (#2979).
