---
section: Fixed
---
- A BACnet/SC link whose stop was cancelled while its hub link reconnected no longer reads as closed on purpose once the reconnect succeeds, so a later failure ends a client's receive side as a failure, not as a stop (#3173).
