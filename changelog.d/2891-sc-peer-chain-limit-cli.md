---
section: Added
---
- **CLI:** `bacnet sc-check` and the pre-dial check warn
  (`chain.over_default_limit`) on a certificate file of more than 4
  certificates. The TUI's doctor names the count and limit of a hub chain
  over this node's limit, and says a hub's `BadCertificate` refusal may mean
  a chain too long (#2891).
