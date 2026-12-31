---
section: Fixed
---
- A send to a router port whose sender died while the router runs fails as that
  port's transport error, not as a stopped router. **Rust API:** a caller that
  matched `OriginateFailure::Stopped` for it now gets `PortDown { network }`
  (#2875).
