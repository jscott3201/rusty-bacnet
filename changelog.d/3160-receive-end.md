---
section: Changed
---
- **Breaking (Rust API, Python API):** a client tells its host when its
  receive side ends (`receive_end`, `receive_ended`, also on
  `bacnet_ops::Client`). A link that fails under it ends its open and later
  requests at once with `Error::ReceiveEnded`, not at their timeouts
  (#3160).
