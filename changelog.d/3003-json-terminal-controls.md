---
section: Security
---
- Device text in the CLI's JSON output could carry control characters to a
  terminal. It and `Inventory::to_json` now write DEL, the C1 controls and
  invisible characters as `\uXXXX` escapes (`bacnet_ops::format::json`); a
  JSON reader gets the same string (#3003).
