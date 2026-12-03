---
section: Added
---
- **Python API:** `BACnetServer` and the three endpoints take a keyword-only
  `protocol_revision` (22, the default, 23 or 24) and have a
  `protocol_revision` property; an `add_*` call for something newer than the
  claim raises `ValueError` naming the revision to claim (#2847).
