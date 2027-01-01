---
section: Migration notes
commit: 6f87f7ae5724c65f169bf3bf1ddc0daf5c7e2813
---
- **Router port errors (Rust and Python APIs, #2875):** for a send through a
  running router to a port that is down, match `Error::Transport` of kind
  `NetworkDown` where code matched `Error::State` with `Lifecycle::Closed`,
  and `OriginateFailure::PortDown` where it matched `Stopped`. In Python,
  catch `BacnetTransportError` where code caught `BacnetStateError` (neither
  derives from the other), or catch `BacnetError`.
