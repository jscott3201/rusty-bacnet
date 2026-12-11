---
section: Migration notes
---
- **Endpoint server and handles (Rust API, #2617):** a node with a Device given no `server(..)` runs the standalone
  default, which lets peers write, where a session ran the read-only server: pass `server(read_only_server())` to
  keep that. `sc_link()`, `mstp_diagnostics()`, `bvlc_tables()` and `foreign_registration()` move to `link()`'s
  `sc`, `mstp` and `bip`; `validate_only()` is `LinkSpec::validate` or a build.
