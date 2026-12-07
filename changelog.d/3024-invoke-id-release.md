---
section: Fixed
---
- A client stopped or dropped on a running node keeps the invoke IDs of
  the requests it ended for one APDU timeout past each request's end, or
  until the node stops, so the node's next client or its server can't
  reuse one, for the same device, while the old frame may still go out
  (#3024).
