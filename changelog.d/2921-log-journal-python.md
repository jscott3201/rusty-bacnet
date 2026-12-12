---
section: Changed
---
- **Python API:** a log added with `storage_path` appends each record to `<storage_path>.journal` and
  synchronizes it every 100 records or once a minute, where it wrote the whole log. A second server on the
  same files raises `BacnetError`. Files 0.16 wrote are upgraded at the first start (#2921).
