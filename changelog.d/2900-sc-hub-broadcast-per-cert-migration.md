---
section: Migration notes
---
- **BACnet/SC hub broadcast sender budget (wire, #2900):** the budget of 1,024
  then 128 a second now belongs to a client certificate, shared by all its
  connections. For a heavy broadcaster with several connections per
  certificate, raise `ScHubBroadcastRatePolicy`'s `sender_burst` and
  `sender_per_second` (Python `broadcast_sender_burst`,
  `broadcast_sender_per_second`) and watch `sender_exhausted` in
  `ScHub::broadcast_drop_counts()` (Python `broadcast_sender_exhausted` in
  `await ScHub.status()`).
