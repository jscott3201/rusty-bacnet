---
section: Fixed
---
- **Breaking (behaviour):** A Notification Forwarder on a router goes by the port a notification came in on: it no longer broadcasts a copy back onto that network, nor sends one to a station that heard the broadcast. A Port_Filter that doesn't name the router's ports refuses the start (#3379).
