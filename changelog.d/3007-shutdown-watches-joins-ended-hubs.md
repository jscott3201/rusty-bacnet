---
section: Fixed
---
- `Client::shutdown_watches` now waits for the last task of every watch hub
  that ended with its last watch, so once it returns no watch task holds the
  low-level client and it can be taken back and stopped (#3007).
