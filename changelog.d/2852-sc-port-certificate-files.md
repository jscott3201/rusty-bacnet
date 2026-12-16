---
section: Added
---
- BACnet/SC port certificate Files take writes through the port's change
  token (`ScPortChangeKind::OperationalCertificate`, `IssuerCertificate`);
  `ScPortChanges::certificates` and `ScNodeTlsConfig::check_port_changes`
  validate them (#2852).
