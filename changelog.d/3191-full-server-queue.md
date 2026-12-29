---
section: Changed
---
- **Router application (#3191):** with the server's queue full, a confirmed event notification is dropped, counted
  in `server_seat_counters().full_drops` and not answered. Before, the client answered it.
