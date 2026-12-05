---
section: Added
---
- **Python API:** `BACnetClient.i_am_arrivals()` (standalone or on an
  endpoint's link) and `BipEndpoint.i_am_arrivals()` yield one `IAmArrival`
  per I-Am received, repeats and duplicates kept, with arrival time, sender,
  destination, forwarding BBMD and router; Rust has `bacnet_ops::arrival`
  (#2612).
