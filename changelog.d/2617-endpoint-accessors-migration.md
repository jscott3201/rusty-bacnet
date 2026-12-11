---
section: Migration notes
---
- **Endpoint accessors (Rust API, #2617):** `sc_link()`, `mstp_diagnostics()`, `bvlc_tables()` and
  `foreign_registration()` move to `link()`'s `sc`, `mstp` and `bip` (`bip.status.snapshot().foreign_registration`);
  `session_role()` is `server().is_some()`; `validate_only()` is `LinkSpec::validate` or a build;
  `build_transport()` is the link's `open_now(LinkNode::silent())?.transport`.
