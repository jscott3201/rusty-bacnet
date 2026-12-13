---
section: Fixed
---
- A log whose two image slots hold one generation no longer fails to start when a record holds a NaN: the
  start compares the two images' octets, as the Audit Log's older read did, so -0.0 and +0.0 now differ there
  (#2921).
