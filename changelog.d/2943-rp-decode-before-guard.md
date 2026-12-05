---
section: Changed
---
- A server no longer makes a malformed ReadProperty request wait behind a
  writer: when a writer holds the database or waits for it, the request is
  decoded before the server waits for the read guard, and one that doesn't
  decode is rejected at once (#2943).
