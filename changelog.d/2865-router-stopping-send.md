---
section: Fixed
---
- A send through a router's application port while the router stops now
  fails as stopped (a closed state, `BacnetStateError` in Python), not as a
  full egress queue to try again (#2865).
