---
section: Added
---
- **Rust API:** `bacnet_types::durable` replaces a file whole and syncs it and
  its directory. Object state, the BDT, profiles, the ledger and MCP's files
  are saved through it; on Windows the rename is written through to the disk,
  so they survive a power loss there too (#2921, #3078).
