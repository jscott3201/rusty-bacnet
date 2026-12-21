---
section: Migration notes
---
- **Custom transports (Rust API, #3160):** A `TransportPort` implemented outside the workspace overrides the new `closed_on_purpose()` to return `true` from the moment its owner's stop or abort closes the link, and before its receive queue closes, until the next start. A wrapper forwards it to the transport it wraps. With the default `false`, every such stop under a client reads as a failed link, and the client's requests end with `Error::ReceiveEnded`.
