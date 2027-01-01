---
section: Changed
---
- **Breaking (files):** an Audit Log's files are upgraded at its first open
  and 0.16 then refuses them. It also keeps `<path>.journal` and
  `<path>.lock`, and refuses a file system without locks unless told to
  (`LockPolicy::WarnIfUnsupported`; Python: `allow_unlocked_storage`)
  (#2921).
