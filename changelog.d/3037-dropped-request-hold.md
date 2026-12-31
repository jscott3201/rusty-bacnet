---
section: Fixed
---
- A confirmed request that its caller drops, or that a stopped client on a
  running node ends, keeps its invoke ID for one APDU timeout or until the
  link stops, so no later request to that device reuses it while the old frame
  may still go out (#3024, #3037).
