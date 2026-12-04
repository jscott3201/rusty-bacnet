---
section: Migration notes
---
- **BACnet/SC hub name check (Rust API, #2855):** `ScInspectedCertificate`
  is now `#[non_exhaustive]`: read its fields, including the new
  `spki_sha256`, from what inspection returns; only `bacnet-transport`
  builds one. `ScTlsReport` stays exhaustive, so a struct literal of it
  needs `peer_name` and `key_pin`. Nothing else changes: the hub name check
  stays on by default, and no key pin is set.
