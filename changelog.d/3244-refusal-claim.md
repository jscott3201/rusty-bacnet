---
section: Fixed
---
- A request that a router refused no longer says that it never reached its
  device while the refusal may have been for another frame of the client,
  such as the acknowledgment of a notification or an unconfirmed request, and
  never says so on a node with a server (#3244).
