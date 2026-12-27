---
section: Changed
---
- A watch's subscribed point is unreachable as soon as its device is silent, no
  longer only once its renewal fails. It keeps its subscription, and goes on by
  a notification or by the first read once the device answers (#3188).
