---
section: Added
---
- **`bacnet-sc-codec` (Rust API):** the BACnet/SC BVLC message codec is a
  crate of its own, `no_std` with an allocator, moved out of
  `bacnet-transport`; `bacnet_transport::sc_frame` re-exports the message
  API, so its public paths stay (#2995).
