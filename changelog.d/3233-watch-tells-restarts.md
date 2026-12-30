---
section: Added
---
- A watch tells each point of a device that restarted, so a host can check what
  it commanded there: `Update::restarted` in Rust, `WatchUpdate.restarted` in
  Python, a notice in the TUI and `restarted` in the MCP point resource. Polls
  find it with no request more (#3233).
