---
section: Security
---
- A refused BACnet/SC dial's error holds nothing raw or unbounded from the
  hub's certificate: the TLS library's text is escaped and cut at 512
  characters, a name refusal leaves the names out, and the CLI prints errors
  escaped (#2909).
