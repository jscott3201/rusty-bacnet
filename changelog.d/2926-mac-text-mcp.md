---
section: Changed
---
- **MCP:** the `router` of a `network-reject` error and of a timeout's
  `router_busy` writes an Ethernet router in colon hex, not `ip:port`, and
  one of the wrong length, or on a link the transport doesn't name, as `0x`
  and hex rather than colon hex or `ip:port` (#2926).
