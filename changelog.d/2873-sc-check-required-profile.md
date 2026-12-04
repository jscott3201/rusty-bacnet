---
section: Added
---
- **CLI:** `bacnet sc-check` warns (`algorithm.beyond_required_profile`) on an
  identity leaf or CA off P-256 and SHA-256, which a peer with only the
  BACnet/SC required profile cannot verify; before a dial it is a notice. The
  lab recipe in `docs/sc-check.md` adds P-384 and RSA-3072 sites (#2873).
