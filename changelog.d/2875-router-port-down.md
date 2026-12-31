---
section: Fixed
---
- **Breaking (Python API):** a send through a router to a port that is down
  raises `BacnetTransportError` (errno `ENETDOWN`), not `BacnetStateError`.
  Rust has `OriginateFailure::PortDown { network }`. For an unknown network
  errno is `ENETUNREACH`, not `None` (#2875).
