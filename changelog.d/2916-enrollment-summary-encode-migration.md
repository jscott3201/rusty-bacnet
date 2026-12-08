---
section: Migration notes
---
- **Enrollment summary (Rust API, #2916):** replace
  `request.try_encode(&mut buf)` with `request.encode(&mut buf)`, and handle
  the `Result` where the old `encode` was called.
