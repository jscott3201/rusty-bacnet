---
section: Migration notes
---
- **Router application (Python API, #3191):** pass `application=True` for
  either string. Replace `BACnetServer(1234, "Name", transport="router",
  router=r)` with `BACnetNode.router(r, 1234, device_name="Name")`, add
  objects to `node.server`, send from `node.client`, and call the node's
  `start()` and `close()`. A `BACnetClient` alone is
  `BACnetClient.router(r)`. Add one `add_bip_network_port` per router port,
  and restart the router before another start on it.
