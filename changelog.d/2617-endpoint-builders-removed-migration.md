---
section: Migration notes
---
- **Endpoint builders (Rust API, #2617):** `BipEndpointBuilder::new(i, p, b)` and `MstpEndpointBuilder::new(s, n)`
  become `Node::builder(BipLink::new(i, p, b))` and `Node::builder(MstpLink::new(s, n))`, with the link's settings
  on the link. `role(Both)`, `role(ServerOnly)`, no `role` call, and `role(ClientOnly)` with a device are each
  `device(id).server(read_only_server())`; `role(ClientOnly)` without a device is `silent_client()`.
  `build_session()?` is `build().await?`.
