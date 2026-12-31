---
section: Migration notes
---
- **Router application (Python API, #3191):** pass `application=True` for either string. Replace
  `BACnetServer(1234, transport="router", router=r)` with `BACnetNode.router(r, 1234)`, add objects to
  `node.server` and send from `node.client`. A `BACnetClient` alone is `BACnetClient.router(r)`.
