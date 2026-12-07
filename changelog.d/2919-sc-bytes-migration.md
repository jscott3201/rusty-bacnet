---
section: Migration notes
---
- **`WebSocketPort` and `decode_sc_message` (Rust API, #2919):** an
  implementation changes `send(&self, data: &[u8])` to `data: Bytes` and
  `recv` to return `Bytes` (`Bytes::from(vec)` is free). Pass
  `decode_sc_message` a `&Bytes`; with borrowed octets,
  `&Bytes::copy_from_slice(octets)`. The payload now shares the input:
  copy it before keeping it longer than the input.
