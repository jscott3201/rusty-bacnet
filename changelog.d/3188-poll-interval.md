---
section: Changed
---
- A watch's poll interval counts from the start of a poll, not from its end,
  so the time a poll takes no longer adds to it. A poll still running when the
  next is due skips it (#3188).
