---
section: Fixed
---
- A BACnet/SC link given a hub connector, a failover hub or a listener of
  another configuration now also stops its port's activations from retiring
  its direct connections, unless its direct dials still go through that
  port (#2852).
