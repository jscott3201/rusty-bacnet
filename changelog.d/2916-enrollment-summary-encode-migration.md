---
section: Migration notes
---
- `GetEnrollmentSummaryRequest`: replace `request.try_encode(&mut buf)` with
  `request.encode(&mut buf)`, and handle the `Result` where the old `encode`
  was called (#2916).
