---
section: Changed
---
- **Breaking (Rust API):** the endpoint builders (`build_session`,
  `build_loopback_session`, `build_hub_session` and the rest) and
  `EndpointSession::start` return `StartError`, which hands back the object
  database: a builder's as given, and a start's once a refusal ends the
  session (#2766).
