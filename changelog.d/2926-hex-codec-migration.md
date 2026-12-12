---
section: Migration notes
---
- **Hex and MAC text (Rust API, #2926):** for `octets::hex`, `hex_sep` and
  `hex_upper` use `bacnet_types::hex::encode`, `Hex::lower(b).separated(c)`
  and `Hex::upper`; for `VmacHex(v)` write `0x` and `Hex::upper(&v)`. For
  `format_mac` use `MacText::new(link, mac)` with the transport's link, or
  `MacText::guessed(mac)` to keep the guess by length; for `format_sc_mac`
  `MacText::new(Some(DataLink::Sc), mac)`, which writes a 3-octet MAC as
  `0x` and hex where `format_sc_mac` wrote `bip6:0x…`.
