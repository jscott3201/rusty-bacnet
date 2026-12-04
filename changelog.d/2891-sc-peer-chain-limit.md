---
section: Security
---
- **Breaking (wire):** BACnet/SC hubs, nodes and direct listeners refuse a peer
  whose TLS chain holds more than 4 certificates, before checking any of them;
  `with_peer_chain_limit` on either TLS configuration sets 1 to 16, and a hub
  counts each refusal (#2891).
