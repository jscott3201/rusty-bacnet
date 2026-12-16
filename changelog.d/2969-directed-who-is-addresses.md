---
section: Security
---
- MCP's `bacnet_discover` refuses a directed Who-Is to 255.255.255.255, to the profile's own broadcast address, or to a
  multicast, loopback or own B/IP address, though a device was discovered there. Only an unknown address was held back,
  and only without a range (#2969).
