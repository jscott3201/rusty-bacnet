---
section: Migration notes
---
- **CLI writes on a profile (#2979):** Give `write` and `writem`
  `--profile NAME`, a profile made in `bacnet tui` that allows write sessions
  and carries its authorization; its transport replaces the transport flags,
  which are refused beside it. A write is refused while a TUI or MCP server
  is connected on that profile, and in builds without the `tui` feature.
  Priority 6 needs a `dangerous` profile.
