---
section: Migration notes
---
- **BACnet/SC test seam (Rust API, #2995):** `bacnet_transport::sc_frame::admission`,
  the hidden module behind `test-support`, is gone. The checks are
  `bacnet_sc_codec::admission` now, also hidden and not a stable API; a
  harness that used them depends on `bacnet-sc-codec`.
