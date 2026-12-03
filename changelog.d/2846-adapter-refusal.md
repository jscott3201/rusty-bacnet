---
section: Changed
---
- **Breaking (Rust API):** `ObjectDatabase::with_object_adapter` returns
  `AdapterRefused` on a refusal. An object the callback left that is newer
  than the claimed Protocol_Revision is taken out of the database and handed
  back in it, so it is never served; `?` into `Error` still works (#2846).
