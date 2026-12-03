---
section: Fixed
---
- A send through a router's application port while the router stops fails
  as stopped (`BacnetStateError` in Python), not as a full queue to retry.
  **Rust API:** a caller matching `OriginateFailure::QueueFull` for a closing
  queue now gets `OriginateFailure::Stopped` (#2865).
