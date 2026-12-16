---
section: Changed
---
- **Breaking (Rust API):** `bacnet_objects::host` and `bacnet_client::host`
  document the interface the workspace's own crates share, outside semver,
  in place of hidden items; `AuditReporterAuthority` and `DeviceAuthority`
  are documented public API (#2929).
