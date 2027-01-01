---
section: Migration notes
---
- **Timeouts (#2928):** give an APDU timeout of 1 to 4294967295 ms; zero was
  accepted before and ended a request at once. Code that matched the texts
  `invalid min-request-interval`, `endpoint session min-request-interval` or
  `invalid apdu-segment-timeout 0 ms` matches `minimum request interval` or
  `APDU segment timeout 0 ms` now.
