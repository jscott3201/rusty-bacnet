---
section: Fixed
---
- Devices behind a router that are known to be silent no longer hold up the
  watched ones beside them: a watch sends one attempt a turn there, and its
  requests that may go unanswered take a quarter of the network's time at most.
  No other request keeps those from going, however busy it is (#3188).
