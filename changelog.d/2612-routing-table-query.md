---
section: Added
---
- **Python API:** `BACnetClient.routing_table(router)`, with `bacnet
  routing-table` and Rust's `BACnetClient::routing_table` (any `ToStation`),
  reads a router's table: Initialize-Routing-Table with no ports, which can't
  update it, to a router here or, by `RoutedTarget`, on another network
  (#2612).
