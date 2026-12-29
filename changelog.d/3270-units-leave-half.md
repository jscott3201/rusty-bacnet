---
section: Fixed
---
- Requests kept together no longer stop a client's polls and other reads: these
  keep half of the request rate, and of the time on the path to a network
  behind a router. The longest time begins with the first request's place, and
  `Turn::send` tells the limits how a request ended (#3270).
