---
section: Security
---
- A File's write or deletion in the CLI, TUI and MCP server no longer takes
  an Object_List or a BACnet/SC port's reference that doesn't decode as
  naming no certificate File, and a File one port names is refused even
  when another port can't be read (#3130).
