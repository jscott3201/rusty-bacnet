---
section: Migration notes
---
- **--format (CLI, #2778):** a value other than `table` or `json` used to
  print the default, a table at a terminal and JSON through a pipe; give
  `table` or `json`, or leave the flag out for that default. Drop `--format`
  and `--json` from `tui` and `mcp` command lines. The refusal exits 2 before
  the write guard, so a write with such a format that exited 4 without
  `--allow-write` exits 2.
