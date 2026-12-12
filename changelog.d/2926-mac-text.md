---
section: Changed
---
- MACs in messages are written one way per link, as targets are typed
  (#2926): the client's router refusals and the server's binding logs say
  `mstp:5`, `bip6:0x0004D2`, `10.0.0.1:47808` or colon hex, and a MAC of
  the wrong length, or on a link the transport doesn't name, `0x` and hex.
