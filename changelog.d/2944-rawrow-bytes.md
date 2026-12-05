---
section: Changed
---
- **Breaking (Rust API):** `bacnet_ops::format::RawRow` holds its value as
  `Bytes`, so a ReadPropertyMultiple value reaches ops, the `bacnet` tool and
  the MCP server as a slice of the received answer, without the copy each
  value took before; the watch hub keeps copies of its own (#2944).
