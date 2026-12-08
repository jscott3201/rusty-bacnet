---
section: Fixed
---
- Saving an object's file, the persisted BDT or the multicast group no longer writes through a file or link
  already at its temporary name: the temporary file is always created new (#2921).
