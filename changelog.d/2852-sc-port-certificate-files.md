---
section: Added
---
- BACnet/SC port certificate Files take writes through the port's change
  token (`ScPortChangeKind::OperationalCertificate`, `IssuerCertificate`);
  `ScPortChanges::certificates` and `ScNodeTlsConfig::check_port_changes`
  validate them. No link takes changes yet (#2852).
