---
section: Changed
---
- **Wire:** on a router's application port, a request or a local write that puts a link address (network 0 and a MAC)
  in a Notification Class Recipient_List is refused, CreateObject's initial values included, since the port can send
  nothing to it. Name the recipient's network (#3291).
