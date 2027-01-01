---
section: Migration notes
---
- **Durable log files (#2921):** a Trend Log, Event Log or Trend Log Multiple's files upgrade at this
  release's first open, and 0.16 then refuses them: back them up first. `<path>.journal` and `<path>.lock`
  belong to the log. Back up and restore the slots and the journal together, with the server stopped. One
  process per log; one file descriptor per open log and a second while it writes. Deleting the slots and
  the journal starts afresh.
