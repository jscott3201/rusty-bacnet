---
section: Migration notes
---
- **Server handlers (Rust API, #2924):** send these requests to a running
  `BACnetServer`, which applies its budgets. A test or benchmark that ran a
  handler on an `ObjectDatabase` turns on `bacnet-server`'s `test-support`
  and calls the hidden `handle_*_configured` form of the file, ReadRange,
  GetAlarmSummary or GetEnrollmentSummary handler with a budget. Those are
  test seams: `test-support` is not a stable API and may change in any
  release.
