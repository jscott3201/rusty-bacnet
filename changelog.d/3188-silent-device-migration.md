---
section: Migration notes
---
- **Watch states (#3188):** `State::Unreachable` (Python `"unreachable"`) and
  its `why` no longer mean that a point isn't subscribed: a subscribed point has
  both while its device is silent, and `watch::hub::Snapshot::source` stays
  `Source::Cov`.
