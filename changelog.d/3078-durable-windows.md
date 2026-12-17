---
section: Added
---
- On Windows, `bacnet_types::durable` writes its rename through to the disk, so saved object state, the
  BDT, profiles, the ledger and a BACnet/SC port's certificates survive a power loss there too, and a
  Windows device can claim revision 24 on the built-in storage (#3078).
