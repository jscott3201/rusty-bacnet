---
section: Fixed
---
- A write batch (the TUI's `writem`, or `bacnet_write` with `batch`) that
  writes an array element and the whole of that array is refused before
  anything is sent: its ledger entry could leave one write untracked or
  its revert stuck (#2988).
