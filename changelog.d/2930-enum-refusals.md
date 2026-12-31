---
section: Changed
---
- **Breaking (Python API):** `units=`, `polarity=` and an `(ErrorClass, ErrorCode)` pair refuse a member of another
  enum with `TypeError`: `units=ErrorCode.UNKNOWN_OBJECT` was unit 31 (#2930).
