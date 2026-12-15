---
section: Fixed
---
- A BACnet/SC hub sweep, exhausted rejection or heartbeat timeout that
  meets a stop leaves the stop's Disconnect-Request to finish, and an
  activation's reconnect fallback runs on the runtime it was made on
  (#2852).
