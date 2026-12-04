---
section: Added
---
- **CLI:** `bacnet sc-check` and the pre-dial check warn
  (`algorithm.beyond_required_profile`) on an identity leaf or CA off P-256
  and SHA-256, which a peer with the BACnet/SC required profile alone cannot
  verify; the lab recipe in `docs/sc-check.md` adds P-384 and RSA-3072 sites
  (#2873).
