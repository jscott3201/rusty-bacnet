---
section: Fixed
---
- A watched device that never answers certain points in one request, but does
  answer others as large, no longer costs every poll a request's full time: after
  two misses the watch asks for those points in halves, and tries them together
  again after an hour (#3188).
