---
section: Security
---
- **Breaking (Rust API):** File_Size of a File a device's BACnet/SC port
  names is for a person only in the CLI, TUI and MCP server, as is any File
  there when the ports can't be read. `file-write` refuses such a File, or
  for an unread port sends it at a terminal with `--profile` (#3117).
