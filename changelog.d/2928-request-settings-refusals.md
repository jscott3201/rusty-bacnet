---
section: Changed
---
- **Breaking:** an APDU timeout of zero, or an APDU or segment timeout of
  more than 4294967295 ms, is refused by a client, an endpoint node,
  `--timeout`, a TUI profile and Python's `apdu_timeout_ms` (ValueError).
  The pacing refusal has new text (#2928).
