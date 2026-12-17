---
section: Added
---
- `bacnet-ops` stages, validates and activates a BACnet/SC port's
  certificates on another device, one call per step. A stage sends nothing
  for a certificate that isn't the slot's or that the client can't send,
  and says when its File may be left empty (#2852).
