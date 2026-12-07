---
section: Security
---
- The write ledger keeps each writer's changes apart, the person at the TUI
  from each MCP agent: a revert puts back only what its writer changed, and
  sends nothing, naming the other writer, while that writer's later change
  to the target stands (#2988).
