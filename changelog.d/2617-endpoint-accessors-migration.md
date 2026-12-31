---
section: Migration notes
---
- **Endpoint accessors (Rust API, #2617):** `EndpointSession`'s `sc_link()`,
  `mstp_diagnostics()`, `bvlc_tables()` and `foreign_registration()` are
  `Node::link()`'s `sc`, `mstp` and `bip` (`bip.tables`,
  `bip.status.snapshot().foreign_registration`); `session_role()` is
  `server().is_some()`; `validate_only()` is `LinkSpec::validate` or a
  build; `build_transport()` is the link's
  `open_now(LinkNode::silent())?.transport`. `coordinator()` is gone.
