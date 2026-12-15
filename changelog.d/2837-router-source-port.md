---
section: Security
---
- **Wire:** Routers on `bacnet-router-core`, `BACnetRouter` included, drop
  and count a frame whose source network their table places behind another
  port, and send no reject toward it, so a station can no longer have the
  router relay back a forged answer from a remote device (#2837).
