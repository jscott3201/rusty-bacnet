---
section: Changed
---
- A confirmed request that got no answer no longer holds up the next ones
  through the same router to that network, and a caller with less time than
  the APDU timeout hears that a router refuses it. If that refusal may be the
  old request's, the error says so (#3240, #3252).
