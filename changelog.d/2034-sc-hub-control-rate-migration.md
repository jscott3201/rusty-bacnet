---
section: Migration notes
---
- **BACnet/SC hub control-message limit (wire, #2034):** the hub now drops a
  client certificate's network-layer messages beyond a burst of 256 and 32 a
  second, shared by all its connections. For a client that legitimately sends
  more, such as a router fronting many networks, raise the limit with
  `ScHubTlsConfig::with_control_rate_limit` (Python
  `ScHub(control_rate_limit=(burst, per_second))`), and watch
  `control_rate_drops` in the hub's status outcomes.
