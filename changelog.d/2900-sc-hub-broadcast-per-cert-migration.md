---
section: Migration notes
---
- **BACnet/SC hub broadcast sender budget (wire, #2900):** the budget of 1,024
  then 128 a second now belongs to a client certificate, shared by all its
  connections. For a client that broadcasts heavily over several hub
  connections under one certificate, raise `sender_burst` and
  `sender_per_second` with `ScHubTlsConfig::with_broadcast_rate_policy` (Python
  `ScHub(broadcast_sender_burst=..., broadcast_sender_per_second=...)`), and
  watch `sender_exhausted` in `ScHub::broadcast_drop_counts()`.
