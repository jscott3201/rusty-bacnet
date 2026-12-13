---
section: Changed
---
- An Audit Log whose damaged journal cannot be copied now opens instead of failing: it serves what it loaded,
  refuses records, holds unconfirmed notifications, reports Reliability UNRELIABLE_OTHER, and tries the copy
  again on a backoff from one second to a minute and at each start (#2921).
