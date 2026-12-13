---
section: Migration notes
---
- **SC port policy (Rust API, #2852):** `authorize_sc_port_change` now
  also decides certificate replacement
  (`ScPortChangeKind::OperationalCertificate`, `IssuerCertificate`). A
  policy that allowed every kind to a principal now lets it change the
  device's identity and trust: match the kinds you mean to allow.
