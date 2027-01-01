---
section: Changed
---
- **Wire:** Every Audit Log serves Reliability, not only one that forwards:
  UNRELIABLE_OTHER while its storage fails and it refuses records, with FAULT
  in Status_Flags. A storage fault is shown before a forwarding one (#2921).
