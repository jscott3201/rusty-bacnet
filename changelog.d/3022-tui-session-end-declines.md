---
section: Fixed
---
- A TUI write or revert confirmation left open when its session ends, on a
  disconnect or a reconnect, now leaves a `declined` audit record with the
  reason `session-ended`; quitting from one declines it too (#3022).
