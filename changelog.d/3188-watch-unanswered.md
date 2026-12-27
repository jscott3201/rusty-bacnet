---
section: Added
---
- A watched point whose device answers but not for it is unreachable for
  `Why::Unanswered` (`"unanswered"` in Python and MCP). In the Rust API,
  `WatchSettings::with_silent_after` sets how many probes a device leaves
  unanswered before it counts as silent (#3188).
