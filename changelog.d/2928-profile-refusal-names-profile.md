---
section: Changed
---
- **TUI and MCP profiles:** a saved profile refused when it is loaded (a
  `timeout_ms` or `min_interval_ms` out of range, or any other setting) is
  reported as `invalid profile NAME: ...`, as one that does not parse
  already was (#2928).
