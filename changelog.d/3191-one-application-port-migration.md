---
section: Migration notes
---
- **Router application (Rust API, #3191):** in place of `into_application_ports()`, call
  `into_application_port()` and build `Node::builder(Prebuilt::new(port)).device(identity).database(db)`. The node
  serves, and its `client()` asks. A client or a server alone takes the same port as its transport.
