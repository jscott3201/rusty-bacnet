---
section: Security
---
- **Breaking (wire):** a DeviceCommunicationControl request that DenyAll or
  the source restriction refuses, and a ReinitializeDevice request with no
  handler or for an undefined state, is denied before its password is
  compared: nothing about the password leaks and no throttle token is spent
  (#2938).
