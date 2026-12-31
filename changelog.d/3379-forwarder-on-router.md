---
section: Fixed
---
- **Breaking (behaviour):** A Notification Forwarder on a router judges each notification by the router port it came in on: it no longer sends a copy back to that network, and Port_Filter works per port. A start refuses a Port_Filter that doesn't name the router's ports (#3379).
