---
section: Changed
---
- **Breaking (Rust API):** the transport, network, endpoint, object, server
  and client crates report lifecycle, configuration, argument, platform and
  limit refusals as the new `Error::State`, `InvalidConfig`,
  `InvalidArgument`, `Unsupported` and `LimitReached`, not as text (#1833).
