---
section: Changed
---
- **Breaking (CLI):** on B/IPv6 a one-shot command with `--foreign-bbmd` fails
  when the BBMD refuses or doesn't answer its registration, and the TUI's `FD`
  reads `held`, `refused` or `no answer`, with B/IP's banners (#2388).
