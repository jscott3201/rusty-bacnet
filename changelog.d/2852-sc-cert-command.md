---
section: Added
---
- `bacnet sc-cert` stages, validates and activates a BACnet/SC port's
  certificates, a step a command. Each needs --allow-write, --profile and
  the device instance typed at a terminal, and is in the audit log before
  it goes; a file that isn't the slot's certificate is refused first
  (#2852).
