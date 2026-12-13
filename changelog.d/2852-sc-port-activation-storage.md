---
section: Changed
---
- **Breaking (Rust API):** a BACnet/SC port activation saves what it puts
  into effect to the server's `ScPortPersistence` before the swap and puts
  it back on a refusal; a port takes changes only with that storage.
  `ScPortStatus::activate` became `prepare` and `ScPortSwap` (#2852).
