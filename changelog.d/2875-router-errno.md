---
section: Fixed
---
- **Python API:** a router-application client's `BacnetTransportError` carries
  errno `ENETUNREACH` for a network the router doesn't know, as documented, and
  `ENETDOWN` for a router port that is down; `errno` was `None` (#2875).
