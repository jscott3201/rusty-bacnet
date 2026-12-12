---
section: Changed
---
- **Breaking (Rust API):** `bacnet_types::hex` (hex encoding and decoding
  without allocation) and `bacnet_types::mac_text` (a MAC as its link writes
  it) replace `bacnet_ops::octets`, `bacnet_ops::target::{format_mac,
  format_sc_mac}` and `bacnet_types::bip6_vmac::VmacHex` (#2926).
