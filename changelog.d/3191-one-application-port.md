---
section: Removed
---
- **Breaking (Rust API):** `StartedRouter::into_application_ports()` and `RouterApplicationPorts` are removed. A
  client and a server at the router's address are one `Node` on `into_application_port()`, with no 60-second limit
  on their timeouts (#3191).
