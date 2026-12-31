---
section: Fixed
---
- One object that never answers, or a request a device drops for its size, no
  longer makes every watched point of that device unreachable: only a point
  that doesn't answer alone is. The watch asks for such points in smaller
  requests, and together again after an hour (#3188).
