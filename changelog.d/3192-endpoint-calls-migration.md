---
section: Migration notes
---
- **Endpoint calls (Python API, #3192):** `await endpoint.client()` and `.server()` become `node.client` and `node.server`, which the node alone stops. `endpoint.add_*(present_value=...)` is the same on `node.server`. `frames`, `i_am_arrivals`, `read_bdt`, `read_fdt`, `foreign_registration`, `connection_events`, `connection_status` and `sc_peer_info` are `node.client`'s. `EndpointStatus` is `NodeStatus`.
