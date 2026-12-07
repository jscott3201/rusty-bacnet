---
section: Changed
---
- **Breaking (Rust API):** `WebSocketPort::send` takes `Bytes` and `recv`
  returns `Bytes`, and `decode_sc_message` takes `&Bytes` and slices the
  payload out of it instead of copying (#2919). That removes this stack's
  own copy of every message it sends, the hub's copy per recipient, and
  the payload copy at decode. The WebSocket driver still copies each
  message into its write buffer once per send.
