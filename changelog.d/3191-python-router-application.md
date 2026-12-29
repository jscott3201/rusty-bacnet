---
section: Changed
---
- **Breaking (Python API):** `BACnetRouter`'s `application` is a bool, in place of `"client"` and
  `"client_and_server"`, and `BACnetServer(transport="router")` and its `router` keyword are removed: use
  `BACnetNode.router` (#3191).
