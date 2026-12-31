---
section: Migration notes
---
- **Confirmation text (MCP, #3002):** a program that reads it finds each
  value after a label. A write's `- TARGET: 55 -> 42` is now `- TARGET`,
  then `now: 55` and `writes: 42`. An old value that couldn't be read is
  `?`; it was `NULL`, which now means an empty priority slot only.
