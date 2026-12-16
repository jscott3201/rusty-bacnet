---
section: Added
---
- An application that dials its own BACnet/SC link works out what to put in
  force before the first dial, and what its storage keeps, with
  `ScPortInForce::before_dial`, by the rules the server's builders use
  (#2852).
