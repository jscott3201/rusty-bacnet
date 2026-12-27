---
section: Changed
---
- A watch's subscribed point is unreachable as soon as its device is found
  silent, no longer only once its renewal fails. It keeps its subscription, and
  goes on by a notification or by the first read once the device answers
  (#3188). A watch that polls none of the device's points and sets no check
  reads sends nothing between renewals, so it finds that out at the next one.
