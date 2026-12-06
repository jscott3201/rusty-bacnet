---
section: Changed
---
- **MCP:** `bacnet_revert` leaves an entry an older release wrote for the
  person-only group in the ledger, lists it under `skipped` (counted in
  `left_for_a_person`, beside `reverted`), audits it, and is no longer an
  error for it (#2973).
