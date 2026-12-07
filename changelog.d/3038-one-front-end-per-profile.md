---
section: Changed
---
- **CLI, TUI, MCP:** One front end has a profile at a time: a TUI session,
  `bacnet mcp serve` or one-shot write started while another has it is
  refused, naming that process and its id. A passive TUI session still runs
  beside them; to watch an agent, give the TUI its own profile (#3038).
