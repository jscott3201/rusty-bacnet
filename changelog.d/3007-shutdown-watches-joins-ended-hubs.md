---
section: Fixed
---
- `Client::shutdown_watches` now also waits for the notification receiver
  and schedulers of a watch hub that ended with its last watch, so those no
  longer hold the low-level client after it returns (#3007).
