---
section: Changed
---
- **Breaking (Python API):** `BACnetClient` and `BACnetServer` are made by
  their link's constructor, `.bip`, `.ipv6`, `.sc` or `.mstp`, and a client
  on a router by `.router`, with the new `BACnetNode`'s keywords.
  `BACnetClient(...)`, `BACnetServer(...)` and `transport=` are gone
  (#2930).
