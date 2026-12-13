---
section: Changed
---
- **Breaking (files):** an Audit Log's files are upgraded at its first open and 0.16 then refuses them. It also
  keeps `<path>.journal` and `<path>.lock`, and refuses to open on a file system without locks unless
  `allow_unlocked_storage` is set (#2921).
