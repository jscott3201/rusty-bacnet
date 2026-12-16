---
section: Migration notes
---
- **SC port storage (Rust API, #2852):** an `ScPortPersistence` of your own
  returns `ScPortSaveError` from `save`; `?` and `into()` make `Failed` of an
  `Error` or an I/O error. Return `NeverDurable` with a reason only where no
  save can ever survive a power loss. On Windows supply your own storage, or
  claim revision 23, until #3078.
