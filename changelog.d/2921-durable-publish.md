---
section: Added
---
- **Rust API:** `bacnet_types::durable` replaces a file whole through a synced temporary file and syncs its
  directory. Object state, the BDT and multicast files, profiles, the ledger and MCP's files all save through
  it, with one temporary name and one rule for a directory that can't be synced (#2921).
