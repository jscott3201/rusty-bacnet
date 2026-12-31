---
section: Migration notes
---
- **CLI writes for a person only (#2979):** Off a terminal, a `write` or
  `writem` holding a Command object's Present_Value, a Program's
  Program_Change or a Network Port's Command is refused (`person-only`,
  status 4), whatever `--accept-tier` says: run it at a terminal. An OS user
  (`USER`, or `USERNAME`) the ledger can't name is refused too
  (`principal-unusable`), as is a write the planner refuses (`blocked`).
