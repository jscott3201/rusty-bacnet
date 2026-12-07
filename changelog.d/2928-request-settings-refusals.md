---
section: Changed
---
- **Breaking:** an APDU timeout or segment timeout of zero, or of more than
  4294967295 ms, is refused by a client, an endpoint session, `--timeout`, a
  TUI profile and Python's `apdu_timeout_ms` (ValueError). The pacing
  refusal has new text (#2928).
