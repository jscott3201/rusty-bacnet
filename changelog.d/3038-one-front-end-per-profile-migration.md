---
section: Migration notes
---
- **One front end per profile (#3038):** `bacnet mcp serve` and a TUI
  session no longer share a profile, in either order: a server started
  beside a connected TUI exits 1 before reading stdin, a TUI beside a server
  gets a retryable connect error, and a second `bacnet tui` doesn't connect.
  Give the TUI its own profile or attach the agent (`bacnet mcp connect`);
  passive watching needs B/IP with `share_port` on both. Holders are named
  with their pid, not on Windows; a 0.16.0 binary takes no marker.
