---
section: Added
---
- **CLI:** with `--sc-authentication`, `bacnet sc-check` also has the TLS
  library verify the certificate chain against the CA file under the
  policy, as a client and as a server certificate: `authentication.accepted`
  or `authentication.not_accepted`, with the library's reason (#2872).
