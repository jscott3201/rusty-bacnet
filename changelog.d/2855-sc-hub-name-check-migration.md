---
section: Migration notes
---
- **BACnet/SC hub name check (Rust API, #2855):** a struct literal of
  `ScInspectedCertificate` needs `spki_sha256`, and one of `ScTlsReport`
  needs `peer_name` and `key_pin`. Nothing else changes: the hub name check
  stays on by default, and no key pin is set.
