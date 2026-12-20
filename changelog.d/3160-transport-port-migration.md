---
section: Migration notes
---
- **Custom transports (Rust API, #3160):** A `TransportPort` implemented outside the workspace overrides the new `closed_on_purpose()` to return `true` once its owner has stopped or aborted it, and a wrapper forwards it to the transport it wraps. With the default `false`, every such stop under a client reads as a failed link, and the client's requests end with `Error::ReceiveEnded`.
