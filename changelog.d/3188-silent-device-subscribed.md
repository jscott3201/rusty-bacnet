---
section: Changed
---
- A watch's subscribed point is unreachable once its device is found silent, not
  only when its renewal fails; with nothing polled or checked, that is still at
  the next renewal. It keeps its subscription, and goes on by a notification or
  by the first read once the device answers (#3188).
