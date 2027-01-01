---
section: Added
---
- A BACnet/SC port's certificates can be replaced through its Files. The TLS
  library checks a new set before it goes into effect, `FileScPortPersistence`
  keeps it across restarts, and a change that would shut out the hub in use is
  refused (#2852).
