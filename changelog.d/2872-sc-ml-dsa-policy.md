---
section: Added
---
- **Rust API:** `ScAuthenticationPolicy` (`AnySupported` by default, opt-in
  `MlDsaRequired`) with `with_authentication_policy` on `ScNodeTlsConfig` and
  `ScHubTlsConfig`: ML-DSA-65 and ML-DSA-87 certificates only, with
  `HybridRequired`. A refusal is `ScTlsFailure::Authentication` (#2872).
