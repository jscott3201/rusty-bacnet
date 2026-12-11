---
section: Migration notes
---
- **Endpoint builders (Rust API, #2617):** `BipEndpointBuilder::new(i, p, b)`, `MstpEndpointBuilder::new(s, n)` and
  `ScEndpointBuilder::new(vmac, uuid)` become `Node::builder` over `BipLink::new(i, p, b)`, `MstpLink::new(s, n)`
  or `ScHubLink::new(hubs, vmac, uuid)` (`ScSocketLink` for a dialed socket), with link settings on the link.
  `role(Both)` or `ServerOnly` is `device(id)`, `ClientOnly` `silent_client()`; `build_session()?` is
  `build().await?`.
