---
section: Security
---
- A flood of B/IPv6 sources could push real peers out of a node's address
  table. Each on-link address now gets at most 16 entries and each off-link
  /64 1,024, and a peer heard directly in the last 5 minutes is never replaced
  (#2971).
