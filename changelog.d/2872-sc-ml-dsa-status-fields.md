---
section: Changed
---
- **Breaking (Rust API):** `ScHubStatus` gains `authentication_policy` and is
  now `#[non_exhaustive]`: read its fields, and match it with `..`. A TLS
  handshake message over the library's size limit is the new
  `ScTlsFailure::HandshakeMessageTooLarge` (#2872).
