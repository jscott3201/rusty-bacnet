---
section: Changed
---
- Every Audit Log serves Reliability, not only one that forwards: UNRELIABLE_OTHER while its storage fails it
  (it refuses records, or a damaged journal's copy is owed), and Status_Flags' FAULT follows. A storage fault
  wins over a forwarding one (#2921).
