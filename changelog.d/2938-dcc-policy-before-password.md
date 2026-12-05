---
section: Security
---
- **Breaking (wire):** a DeviceCommunicationControl request that DenyAll or
  the source restriction refuses, and a ReinitializeDevice request to a server
  with no handler, is denied before its password is compared: the requester
  learns nothing about the password and spends no throttle token (#2938).
