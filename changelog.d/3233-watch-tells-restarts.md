---
section: Added
---
- **Breaking (Rust API):** a watch tells each point of a device that it finds
  restarted, so a host can check what it commanded there: `Update::restarted` in
  Rust, `WatchUpdate.restarted` in Python, a notice in the TUI and `restarted` in
  the MCP point resource (#3233).
