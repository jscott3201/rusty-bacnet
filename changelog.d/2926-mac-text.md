---
section: Changed
---
- MACs are written one way per link, as targets are typed (`mstp:5`,
  `bip6:0x0004D2`, `10.0.0.1:47808`, colon hex for Ethernet), or as `0x` and
  hex when the length or link doesn't fit: in messages, CLI and TUI address
  columns, and the `router` fields of MCP and Python (#2926).
