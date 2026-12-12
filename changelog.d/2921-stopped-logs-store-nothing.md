---
section: Changed
---
- **Breaking (behaviour):** a Trend Log, Event Log or Trend Log Multiple stores nothing more once its server
  has stopped: it serves on, warns once when it takes a record, and refuses `set_commit_cadence`. Build new
  log objects on the files for a new server (#2921).
