---
section: Changed
---
- **Breaking (Rust API):** `bacnet_ops::Client::confirm_among` takes the
  network the device is named on, and `bacnet_tool::safety::revert_address`
  returns a `RevertTo` (#3268).
