---
section: Migration notes
---
- **Hex and MAC text (Rust API, #2926):** for `octets::hex`, `hex_sep` and
  `hex_upper` use `bacnet_types::hex::encode`, `Hex::lower(b).separated(c)`
  and `Hex::upper`; for `VmacHex(v)` write `0x` and `Hex::upper(&v)`. For
  `format_mac` and `format_sc_mac` use `MacText::new(None, mac)` and
  `MacText::new(Some(DataLink::Sc), mac)`: one octet is now `mstp:7`, and a
  MAC of another length `0x` and hex.
