---
section: Migration notes
---
- **Endpoint builders and start (Rust API, #2766).** `build_session`,
  `build_loopback_session`, `build_hub_session` and `EndpointSession::start`
  return `Result<_, StartError>` (`bacnet_endpoint::StartError`), as the newer
  builders do. `?` into `bacnet_types::error::Error` still works; elsewhere
  add `.map_err(Error::from)`, match on `error()`, or take `into_parts()` for
  the error and the database.
