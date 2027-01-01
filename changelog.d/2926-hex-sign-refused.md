---
section: Fixed
---
- Hex text no longer takes a sign: `+f` in a MAC target, an MCP cursor or
  token, or octets to decode was read as `0x0F` and is now refused. An MS/TP
  target's hex form takes one or two digits, so `mstp:0x005` is refused
  (#2926).
