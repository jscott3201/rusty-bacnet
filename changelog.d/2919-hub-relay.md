---
section: Changed
---
- **BACnet/SC hub:** a unicast relay finds its destination with one lookup
  instead of scanning every client, and a broadcast shares one buffer among
  its recipients instead of copying it for each (#2919).
