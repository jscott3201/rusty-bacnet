---
section: Changed
---
- **Breaking (Rust API):** `GetEnrollmentSummaryRequest::encode` returns a
  `Result` and no longer panics on an out-of-range filter or an enrollment
  filter MAC longer than `MAX_MAC_LEN`; `try_encode` is removed (#2916).
