---
section: Migration notes
---
- **`BACnetNode.router` (Python API, #3191):** `device_name` is keyword-only, and the node's `start()` and
  `close()` replace the server's `start()` and `stop()`. Add one `add_bip_network_port` per router port, and
  restart the router before another start on it.
