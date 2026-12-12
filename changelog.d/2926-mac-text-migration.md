---
section: Migration notes
---
- **MAC text in MCP and Python (#2926):** code that reads MCP's `router`
  (`network-reject`, `router_busy`), Python's `router` and `busy_router`, or
  `IAmArrival.link_source` as `ip:port`: take an Ethernet MAC as colon hex,
  and a value starting `0x` as the raw MAC (a wrong length, or a link the
  transport doesn't name), which no target takes; pass every other form back
  as a target unchanged.
