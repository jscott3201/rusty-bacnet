---
section: Changed
---
- **Breaking (CLI):** One front end has a profile at a time: a TUI session,
  `bacnet mcp serve` or one-shot write started while another has it is
  refused, naming the holder and its pid (not on Windows). A passive TUI
  session may still run beside them, on B/IP with the port shared (#3038).
