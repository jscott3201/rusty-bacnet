---
section: Fixed
---
- The CLI's JSON output writes DEL, the C1 controls and the bidirectional
  and other invisible format characters as `\uXXXX` escapes in every
  string, names and decoded text included, so none reaches a terminal raw;
  a JSON reader gets the same string (#3003).
