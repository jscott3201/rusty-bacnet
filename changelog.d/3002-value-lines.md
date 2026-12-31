---
section: Security
---
- **Breaking (confirmation text):** write and revert confirmations in the
  TUI, the one-shot CLI and MCP give each value a labelled line, so text in
  one can't pass for the other or for an arrow (#3002). An MCP host narrower
  than 80 columns can still wrap a value.
