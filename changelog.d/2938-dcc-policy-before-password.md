---
section: Security
---
- **Breaking (wire):** a DeviceCommunicationControl request that DenyAll or
  the source restriction refuses is denied before its password is compared,
  so a refused host learns nothing about the password and spends nothing from
  the password throttle (#2938).
