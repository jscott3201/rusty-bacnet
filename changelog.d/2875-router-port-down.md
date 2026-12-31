---
section: Fixed
---
- A send through a router to a port that is down fails as that port's error,
  not as a stopped router: Rust `OriginateFailure::PortDown { network }`,
  Python `BacnetTransportError` with errno `ENETDOWN`. For a network the
  router doesn't know, Python's errno is `ENETUNREACH`, not `None` (#2875).
