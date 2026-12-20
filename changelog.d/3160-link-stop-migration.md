---
section: Migration notes
---
- **Link stopped under a client (Rust API, Python API, #3160):** A link its owner stops or aborts under a running client, or a router stopped or dropped under its application port, now cuts off the client's open requests at once (`Error::RequestCutOff { sent: true }`), where they waited for their timeout, and refuses later ones as closed (`Lifecycle::Closed`), where B/IP, B/IPv6 and Ethernet gave `Lifecycle::NotRunning`, which can still come in the moment before the client sees the close.
