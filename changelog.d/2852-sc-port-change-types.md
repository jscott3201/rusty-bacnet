---
section: Added
---
- `ScPortStatus::{can_change, check, activate}`, `ScPortChanges` and
  `ScPortRefusal` are what a BACnet/SC link implements to take written
  settings; `bacnet-objects` adds the `ScPortChange` token a change must
  carry. No link implements them yet (#2852).
