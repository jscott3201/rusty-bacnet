---
section: Added
---
- A watch reads its points again on request, all or those named, with no new
  subscription: `WatchControl::read_again` and `read_again_of` in Rust,
  `Watch.read_again` in Python, where `WatchUpdate.check_failures` counts the
  reads of subscribed points that failed (#3232).
