---
section: Fixed
---
- A TUI write or revert confirmation still open when the TUI ends, by a quit,
  a signal or its input ending, now leaves a `declined` audit record, and
  one whose session ends under it gives the reason `session-ended` (#3022).
