---
section: Changed
---
- **Breaking (Rust API):** hidden public items are gone from the crates'
  APIs: `Ledger::begin`, `Ledger::finish` and `RESIZE` in
  `bacnet_tool::safety` are private, test hooks are documented behind their
  features, and what the workspace's own crates share is in `host` modules,
  outside semver (#3189).
