---
section: Added
---
- **CLI:** with `--sc-authentication`, `bacnet sc-check` has the TLS library
  verify the chain against the CA file under the policy:
  `authentication.accepted` or `authentication.not_accepted`, with its
  reason. After a verdict, the JSON `unassessed` list leaves out
  `certificate_path` (#2872).
