---
section: Added
---
- **CLI:** `bacnet sc-check --sc-authentication ml-dsa-required` checks the
  CA file, the chain and the key against the policy, and `docs/sc-check.md`
  has an OpenSSL recipe for an ML-DSA site. The connection doctor has hints
  for an authentication refusal and an oversized hub chain (#2872).
