---
section: Added
---
- **Rust API:** `ScNodeTlsConfig::own_chain_acceptance` asks the TLS
  library's client and server certificate verifiers, under an authentication
  policy, whether they take the configuration's own chain against its own
  trusted CAs (`ScChainAcceptance`, `ScChainRefusal`) (#2872).
