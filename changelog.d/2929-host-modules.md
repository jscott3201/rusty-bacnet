---
section: Changed
---
- **Breaking (Rust API):** hidden items the workspace's crates share are
  documented, outside semver, in `host` modules of `bacnet_objects`,
  `bacnet_server`, `bacnet_client` and `bacnet_endpoint_core`; no
  `__endpoint_*` name is left. `AuditReporterAuthority` and
  `DeviceAuthority` are public (#2929).
