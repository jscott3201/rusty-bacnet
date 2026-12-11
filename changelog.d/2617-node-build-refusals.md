---
section: Changed
---
- **Breaking (Rust API):** a node's build refuses what a session's start refused before: a server builder on a
  silent client, or one bringing a transport, database or registered port; a non-IP link's registered port; SC at
  revision 24. Audit bindings with no Reporter are refused, not ignored (#2617).
