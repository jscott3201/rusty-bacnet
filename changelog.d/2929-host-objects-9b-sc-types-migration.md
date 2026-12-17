---
section: Migration notes
---
- **BACnet/SC port types (Rust API, #2929):** `ScPortChange` (whose
  `new_internal` is `new`), `ScPortTarget`, `ScPortPending`,
  `ScPortVerdict`, `ScPortPrepared` and `ScCertificateWrite` moved from
  `network_port` to `bacnet_objects::host`, and `ScCertificatePems` from
  `database`.
