---
section: Migration notes
---
- **CLI writes for a person only (#2979):** Off a terminal, a `write` or
  `writem` holding a Command object's Present_Value, a Program's
  Program_Change or a Network Port's Command is refused (`person-only`,
  status 4), whatever `--accept-tier` says: run it at a terminal. An OS user
  (`USER`, or `USERNAME`) the ledger can't name is refused
  (`principal-unusable`), and a write the planner refuses now exits with
  status 4 (`blocked`) rather than 1.
