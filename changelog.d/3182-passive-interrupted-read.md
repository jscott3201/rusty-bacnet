---
section: Fixed
---
- `PassiveBip::recv_from` reads again after a read that a signal interrupts, so one no longer ends the TUI's passive capture (#3182).
