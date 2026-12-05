---
section: Changed
---
- **Breaking (CLI):** an unknown `--format`, or one the command doesn't print
  (only `inventory` prints `csv`; `tui` and `mcp` take no `--format` or
  `--json`), is a usage error (status 2) naming the formats it prints, not the
  default output (#2778).
