---
section: Changed
---
- A watch's poll interval counts from the start of a poll, not its end; a poll
  still running when the next is due skips it. A check read that disagrees is
  repeated no sooner than one poll interval after it came back, so a late
  notification doesn't count as silence (#3188).
