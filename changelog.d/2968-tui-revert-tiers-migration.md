---
section: Migration notes
---
- **TUI revert (#2968):** reverting an agent's change, or one of your own
  above T1, now needs an armed session (`W`) and a confirmation per device:
  Enter at T1, `y` at T2, the device instance typed at T3. Your own T1
  changes still revert on the ledger's `y`, armed or not.
