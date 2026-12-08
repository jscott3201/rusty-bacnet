---
section: Security
---
- The CLI's JSON output and `Inventory::to_json` write DEL, the C1
  controls and the bidirectional and other invisible characters as
  `\uXXXX` escapes in every string, names and decoded text included, so a
  device can't reach a terminal through them; a JSON reader gets the same
  string (#3003).
