---
section: Fixed
---
- A confirmed request dropped by its caller keeps its invoke ID for one
  APDU timeout, or until its node's link stops, so the client's or the
  node's next request to the same device can't reuse it while the old
  frame may still be queued (#3037).
