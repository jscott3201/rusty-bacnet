---
section: Migration notes
---
- **Endpoint server (Rust API, #2617):** a node with a Device given no `server(..)` accepts writes and time
  synchronization from any peer, as a standalone server does. A session with a server role ran the read-only
  server, and a client-only one with a device served nothing: to keep a node closed to writes, pass
  `server(read_only_server())` beside `device(id)`. Keep that, or a builder whose policy decides mutations, before
  dropping a refused `silent_client()` from a node with a device.
