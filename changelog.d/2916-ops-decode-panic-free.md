---
section: Changed
---
- The frame decode in `bacnet-ops-core`, which the CLI, TUI, MCP server and
  Python read captures through, refuses unchecked indexing, `unwrap`,
  `expect`, `panic!` and overflowing arithmetic at lint time; every frame
  decodes as before (#2916).
