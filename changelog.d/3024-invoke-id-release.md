---
section: Fixed
---
- A client on a node's seat that stops or is dropped keeps the invoke IDs
  of the requests it ended for one APDU timeout, so the node's next client
  or its server can't reuse one, for the same device, while the old frame
  may still go out (#3024).
