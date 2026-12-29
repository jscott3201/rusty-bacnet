---
section: Migration notes
---
- **Router application (Python API, #3191):** pass `application=True` for either string. Replace
  `BACnetServer(1234, transport="router", router=r)`, alone or beside a client, with `BACnetNode.router(r, 1234)`:
  add objects to `node.server`, with one `add_bip_network_port` per router port, and send from `node.client`. A
  `BACnetClient` alone stays as it is. After a start on the port, restart the router before the next.
