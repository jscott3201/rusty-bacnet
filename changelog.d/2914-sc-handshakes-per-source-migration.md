---
section: Migration notes
---
- **BACnet/SC hub admission limits (Rust API, #2914):** give
  `ScHubAdmissionLimits` literals `max_handshakes_per_source` (or
  `..Default::default()`) and `ScHubAdmissionLimits::new` a third argument;
  `DEFAULT_MAX_HANDSHAKES_PER_SOURCE` is 8 and applies once half of
  `max_handshakes` are pending. A direct listener caps 4 per source always
  (`DirectAcceptConfig::with_max_handshakes_per_source`). Raise either where
  many nodes behind one NAT address or in one off-link IPv6 /64 reconnect at
  once.
