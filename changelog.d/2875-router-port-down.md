---
section: Fixed
---
- **Breaking (Rust and Python APIs):** a send through a router to a port that
  is down fails with `Error::Transport`, not `Error::State`, and in Python
  with `BacnetTransportError`, not `BacnetStateError`. `originate` gives
  `PortDown`. Python's errno for an unknown network is `ENETUNREACH` (#2875).
