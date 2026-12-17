---
section: Fixed
---
- `Device::sc_port` returns an Abort that ended the read of a certificate
  File's reference as that Abort (`OpsError::Refused`; in Python
  `BacnetAbortError`), no longer as the port naming no certificate File
  (`NoCertificateFiles`, `BacnetNoCertificateFilesError`) (#3117).
