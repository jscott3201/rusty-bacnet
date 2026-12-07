---
section: Changed
---
- **Breaking (Rust API):** `WebSocketPort::send` takes `Bytes`, `recv`
  returns `Bytes`, and `decode_sc_message` takes `&Bytes` and slices the
  payload out of it (#2919). The stack no longer copies a message per send,
  per hub recipient or at decode; the WebSocket driver still copies once
  per send.
