---
section: Migration notes
---
- **Endpoint server (Rust API, #2617):** a node with a Device given no `server(..)` accepts writes and time
  synchronization from any peer, as a standalone server does. A session with a server role ran the read-only
  server: pass `server(read_only_server())` beside `device(id)` to keep that. A client-only session with a
  device served nothing; as a node it answers reads and Who-Is, read-only with that call.
