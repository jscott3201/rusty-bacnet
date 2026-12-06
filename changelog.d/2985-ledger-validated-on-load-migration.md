---
section: Migration notes
---
- **Ledger checked on load (#2985):** a ledger from an older release is
  refused only if it holds something no write records now, such as a value
  that doesn't decode, more than 10,000 entries or more than 32 MiB. The
  TUI and MCP name the file and why; move it aside to write again, and
  check the devices it lists by hand. In Rust, match on `OpenError` where
  `Ledger::open` returned a `String`.
