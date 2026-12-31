---
section: Fixed
---
- `bacnet-ops` watch: a point no longer gains a COV_Increment row that the
  application never asked for, where the device leaves requests for that
  property unanswered (#3320).
