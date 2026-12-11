---
section: Added
---
- A BACnet/SC hub records its clients' connections and, like a direct
  listener, the last connection requests it refused. `ScHub::port_status`
  lends them to the device's Network Port (`ScHubFunction`) for the hub
  function rows of Addendum cc, reachable once revision 24 opens (#2852).
