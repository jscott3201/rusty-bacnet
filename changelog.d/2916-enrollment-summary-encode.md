---
section: Changed
---
- **Breaking (Rust API):** `GetEnrollmentSummaryRequest::encode` returns a
  `Result` and no longer panics on an out-of-range filter; `try_encode` is
  removed (#2916).
