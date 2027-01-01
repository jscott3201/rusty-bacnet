---
section: Changed
---
- A watch's subscribed point is unreachable once its device is found silent,
  not only when its renewal fails. It keeps its subscription, and goes on with
  a notification or the first read once the device answers (#3188).
