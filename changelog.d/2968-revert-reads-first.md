---
section: Fixed
---
- A revert from the TUI or MCP overwrote a value changed since. It now reads
  its target first and leaves an entry that no longer holds the value written;
  its write goes right after that read, and not to an address that has become
  another device's (#2968, #3188).
