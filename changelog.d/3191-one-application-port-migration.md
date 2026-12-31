---
section: Migration notes
---
- **Router application (Rust API, #3191):** in place of
  `into_application_ports()`, give `into_application_port()` to
  `Node::builder(Prebuilt::new(port)).device(identity).database(db)`: the
  node serves, and its `client()` asks. A client or a server alone takes the
  same port. As before, a port starts once: restart the router before the
  next start.
