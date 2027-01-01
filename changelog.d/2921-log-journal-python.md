---
section: Changed
---
- **Python API:** a log added with `storage_path` appends to a journal beside
  it instead of writing the whole log each time: synced for each record of an
  Audit Log, else every 100 records or once a minute. Files 0.16 wrote are
  upgraded. A second server on them raises `BacnetError` (#2921).
