---
section: Security
---
- **Breaking (CLI):** One-shot `write` and `writem` run on a profile
  (`--profile NAME`) through the TUI's planner, tiers, ledger and audit log:
  the TUI on that profile lists and reverts them, and a T2 or T3 change needs
  a typed confirmation or `--accept-tier` (#2979).
