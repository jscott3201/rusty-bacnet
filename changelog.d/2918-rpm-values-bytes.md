---
section: Changed
---
- **Breaking (Rust API):** A ReadPropertyMultiple result's value is `Bytes`, a
  slice of the ACK it was decoded from, and `ReadPropertyMultipleACK::decode`
  takes `&Bytes` (#2918).
