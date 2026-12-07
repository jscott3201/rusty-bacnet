---
section: Migration notes
---
- **Timeouts (#2928):** give an APDU timeout of 1 to 4294967295 ms; zero
  was accepted before and ended a request at once. Code that matched the
  texts `invalid min-request-interval` or `endpoint session
  min-request-interval` matches `minimum request interval` now. A session
  with a `device` takes its segment timeout from the identity; set the same
  one in `requests`, or none.
