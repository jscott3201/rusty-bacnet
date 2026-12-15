---
section: Changed
---
- **Breaking (Rust API):** hidden items moved to `host` modules:
  `bacnet_server::host` and `bacnet_endpoint_core::host` now document the
  interface the workspace's own crates share, outside semver; the
  `__endpoint_*` aliases are gone (#2929).
