---
section: Changed
---
- **Python API:** refusals from the transports, endpoints, router, objects,
  server, client and saved state keep their exception types (lifecycle ones
  aside, now `BacnetStateError`), but their messages no longer start with
  `encoding error: `, nor some with `value out of range: ` (#1833).
