---
section: Added
---
- An Audit Log whose storage refuses records holds unconfirmed notifications in memory, up to
  `MAX_HELD_NOTIFICATION_OCTETS` (1 MiB encoded), and stores them once storage is back. Past it the newest are
  dropped and counted (`held_notifications_dropped`); a restart loses what is held (#2921).
