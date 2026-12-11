---
section: Added
---
- Test-only: a fuzz target for the frame decode in `bacnet-ops-core`, which
  checks that the summary and field tree of any frame agree and that every
  field's octets lie inside the frame and its parent field (#2851).
