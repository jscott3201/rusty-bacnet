---
section: Fixed
---
- **Breaking (Rust API):** every built-in event reporter refuses an event
  transition commit while Event_Detection_Enable is FALSE, NORMAL targets
  included, with the new `EventTransitionCommitError::DetectionDisabled`; the
  server never made such a commit, so the wire is unchanged (#2179, #2271).
