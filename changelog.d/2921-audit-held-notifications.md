---
section: Added
---
- An Audit Log whose storage fails, at start or later, holds unconfirmed
  notifications in memory, up to `MAX_HELD_NOTIFICATION_OCTETS` (1 MiB), and
  stores and forwards them once storage is back. Past that the newest are
  dropped and counted; a restart loses what is held (#2921, #3088).
