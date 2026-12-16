---
section: Added
---
- A BACnet/SC device can claim protocol revision 24. It needs its link's
  Network Port, certificate storage, a ReinitializeDevice handler, a link that
  reconnects, whole-second timers and a key that can sign a request; a start
  without one is refused before it dials (#2852).
