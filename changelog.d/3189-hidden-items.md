---
section: Changed
---
- **Breaking (Rust API):** three hidden public items are left in the crates,
  each with its reason: test hooks are documented behind their features, and
  what the workspace's own crates share is in `host` modules, outside semver
  (#3189).
