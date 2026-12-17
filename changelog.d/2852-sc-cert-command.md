---
section: Added
---
- `bacnet sc-cert` stages, validates and activates a BACnet/SC port's
  certificates, a step a command, each needing --profile and the device
  instance typed at a terminal. A file that isn't the slot's certificate is
  refused first; an activation with nothing pending sends nothing (#2852).
