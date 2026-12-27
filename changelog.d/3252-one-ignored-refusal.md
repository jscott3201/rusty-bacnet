---
section: Fixed
---
- A caller that gives its requests less time than the APDU timeout now hears
  that a router refuses their network. After a dropped request the client
  ignores one such refusal, which may be for it, and no longer all of them
  (#3252).
