---
section: Changed
---
- **Breaking (Rust API):** `WebSocketPort::send` takes `Bytes` and `recv`
  returns `Bytes`, and `decode_sc_message` takes `&Bytes` and slices the
  payload out of it instead of copying, so a BACnet/SC message crosses the
  socket without a copy on either side (#2919).
