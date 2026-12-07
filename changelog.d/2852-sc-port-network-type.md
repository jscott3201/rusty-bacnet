---
section: Changed
---
- **Breaking (wire):** A BACnet/SC port's Network_Type reads 64, our
  proprietary value, below protocol revision 24 and SECURE_CONNECT from 24,
  where it read VIRTUAL (Annex AB.1.8 as Addendum cc amends it). VIRTUAL is
  left to the stack's loopback ports (#2852).
