---
section: Fixed
---
- Silent devices behind a router no longer hold up the watched devices beside
  them: a watch sends one attempt a turn there, and its requests that may go
  unanswered take a quarter of the network's time at most. No other request
  keeps those from going, however busy the network is (#3188).
