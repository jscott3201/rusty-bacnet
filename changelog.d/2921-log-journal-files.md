---
section: Changed
---
- **Breaking (files):** the three logs' files are upgraded at the first open and 0.16 then refuses them. A
  log also keeps `<path>.journal` and `<path>.lock`, opens in one process at a time, and keeps a journal
  damaged in the middle as `<path>.journal.damaged.<n>` (#2921).
