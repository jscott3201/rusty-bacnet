---
section: Migration notes
---
- **CLI write tiers and output (#2979):** Off a terminal a T2 or T3 write
  needs `--accept-tier t2` or `t3`; `--yes` never covers it, and every
  `writem` is at least T2. A number is sent as the datatype the property
  holds, as in the TUI. JSON output is `{status, message, device, tier,
  results}`, each result with its outcome and ledger entry; refusals have
  new reasons and `tier` and `audit` fields.
