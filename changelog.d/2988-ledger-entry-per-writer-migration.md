---
section: Migration notes
---
- **Ledger format 2 (#2988):** a `ledger.json` written by 0.16 or earlier
  loads only when empty: revert its entries with that release first, or by
  hand from the file. A file naming a writer no release writes is refused
  too, and in Rust `McpServer::new` refuses a principal no entry may name.
