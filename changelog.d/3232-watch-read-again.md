---
section: Added
---
- A watch reads its points again on request, with no new subscription:
  `WatchControl::read_again` and `read_again_of`, `Watch.read_again` in
  Python. For a subscribed point the update's `via` is then `"check"` in
  Python, and `check_failures` counts such reads that gave no value (#3137,
  #3232).
