---
section: Migration notes
---
- **Port_Filter on a router (#3379):** Leave a Notification Forwarder's `port_filter` out, and the start fills it in with every router port enabled, or name each port once: Port IDs 1 to n, in the order the router was given its ports. `[(0, true)]`, which fits a device with one network port only, now refuses the start.
