---
section: Changed
---
- A server decodes a ReadProperty request before it takes the database read
  guard, so a malformed one is rejected without waiting behind a writer
  (#2943).
