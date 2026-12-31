---
section: Changed
---
- **Breaking (Rust API):** no hidden public items are left in the crates but
  two with a stated reason: test hooks are documented behind their features,
  and what the workspace's own crates share is in `bacnet_types::host`,
  outside semver (#3189).
