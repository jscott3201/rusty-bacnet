---
section: Migration notes
---
- **ReadPropertyMultiple values (Rust API, #2918):**
  `ReadResultElement::property_value` is `Option<Bytes>`: build one with
  `Bytes::from(vec)` or `Bytes::from_static`, and call `.to_vec()` where a
  `Vec<u8>` is needed. `ReadPropertyMultipleACK::decode` takes `&Bytes`;
  wrap borrowed octets with `Bytes::copy_from_slice`.
