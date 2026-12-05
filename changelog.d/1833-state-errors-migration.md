---
section: Migration notes
---
- **Lifecycle errors (Rust and Python API, #1833, #2819):** match
  `Error::State` where you matched `Error::Transport` of kind `NotConnected`
  or `AlreadyExists`. In Python, catch `BacnetStateError` (or `RuntimeError`)
  where a stopped link, a second start (`EEXIST`) or a B/IPv6 foreign device's
  broadcast before its BBMD resolves raised `BacnetTransportError`. A call in
  the wrong state raised a plain `RuntimeError`; now a retry loop on
  `BacnetError` catches it too, so let `BacnetStateError` through.
