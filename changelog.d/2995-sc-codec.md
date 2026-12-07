---
section: Added
---
- **`bacnet-sc-codec` (Rust API):** the BACnet/SC BVLC message codec and its
  receive-admission checks are a crate of their own, `no_std` with an
  allocator, moved out of `bacnet-transport`; `bacnet_transport::sc_frame`
  re-exports the message API, so no path changes (#2995).
