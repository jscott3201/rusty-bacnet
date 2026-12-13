---
section: Added
---
- `snapshot::audit_log::recover` reads an Audit Log's image slots and journal without a file, and the image decoder reads version 5 (`VERSION_JOURNALED`), the image of a log with a journal. The Audit Log writes it from this release (#2921).
