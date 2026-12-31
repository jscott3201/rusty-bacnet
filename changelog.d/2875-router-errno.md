---
section: Fixed
---
- **Python API:** a router-application client's send to a router port that is
  down raises `BacnetTransportError` (errno `ENETDOWN`), not
  `BacnetStateError`: catch the new class. For a network the router doesn't
  know, `errno` is `ENETUNREACH`; it was `None` (#2875).
