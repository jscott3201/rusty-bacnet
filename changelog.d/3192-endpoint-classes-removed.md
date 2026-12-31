---
section: Removed
---
- **Breaking (Python API):** `BipEndpoint`, `ScEndpoint`, `MstpEndpoint` and `EndpointStatus` are gone: `BACnetNode.bip(...)`, `.sc(...)` and `.mstp(...)` run the same client and server on one link, with `BACnetServer()`'s defaults, so peers may write unless told otherwise (#3192).
