---
section: Changed
---
- **BACnet/SC hub:** a unicast relay finds its destination with one lookup
  instead of scanning every client, and a broadcast shares one buffer among
  its recipients instead of copying it for each (#2919). A new benchmark
  suite, `sc_hub_relay`, measures the relay with 100 and 500 clients.
