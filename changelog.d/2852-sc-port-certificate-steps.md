---
section: Added
---
- `bacnet-ops` stages, validates and activates a BACnet/SC port's
  certificates on another device, one call per step: it finds the
  certificate Files by reading the port, refuses input that isn't the
  slot's certificate before sending, and decodes the device's verdict
  (#2852).
