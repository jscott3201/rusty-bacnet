---
section: Added
---
- `bacnet_objects::snapshot` makes the storage formats public, with `encode`
  and `decode` that need only `alloc` (logs, Audit Log slots, Timer and
  Channel configuration, Notification Class, forwarder, Tags, colour, Access
  Rights), so a flash or EEPROM backend stores the file backends' octets
  (#2047).
