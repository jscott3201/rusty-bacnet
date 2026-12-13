---
section: Changed
---
- **Python API:** `add_audit_log` takes `allow_unlocked_storage` (default `False`); a log added with
  `storage_path` journals each change and refuses to start on storage without file locks unless it is set.
  A second server on the same files raises `BacnetError` (#2921).
