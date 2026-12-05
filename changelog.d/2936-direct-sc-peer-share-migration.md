---
section: Migration notes
---
- **Direct BACnet/SC peer limits (#2936):** direct peers that present one
  certificate now share one per-peer share of the server's request and
  segmented-response limits, whatever their VMACs. Give each node its own
  certificate, or raise `max_confirmed_in_flight_per_peer`,
  `max_unconfirmed_in_flight_per_peer` and `max_segmented_responses_per_peer`
  to cover the group.
