---
section: Changed
---
- **Breaking (Rust API):** object and network crates hide nothing, and
  transport only its warning macro's `$crate` path: what workspace crates
  share is in documented `host` modules, `bacnet_server::host`'s traits are
  sealed, and what an application's object needs is public (#2929).
