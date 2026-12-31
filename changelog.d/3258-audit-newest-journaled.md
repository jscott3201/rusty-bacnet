---
section: Fixed
---
- `snapshot::audit_log::newest` refuses a journaled (version 5) image with
  `UnknownVersion` instead of returning it without the journal's records; use
  `recover` for such a log (#3258). By Andrew Rodgers, ACE IoT Solutions.
