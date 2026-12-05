---
section: Migration notes
---
- **BACnet/SC hub admission limits (Rust API, #2914):** give
  `ScHubAdmissionLimits` literals `max_handshakes_per_source` (or
  `..Default::default()`) and `ScHubAdmissionLimits::new` a third argument;
  `DEFAULT_MAX_HANDSHAKES_PER_SOURCE` is 8. Raise it, here or on
  `DirectAcceptConfig`, where many nodes behind one NAT address or in one
  IPv6 /64 reconnect at once.
