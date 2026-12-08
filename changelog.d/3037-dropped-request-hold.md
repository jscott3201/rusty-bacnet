---
section: Fixed
---
- A confirmed request dropped by its caller, even before its frame went
  out, keeps its invoke ID for one APDU timeout or until its node's link
  stops, so no later request to the same device reuses it while the old
  frame may still be queued (#3037).
