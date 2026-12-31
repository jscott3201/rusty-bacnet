---
section: Fixed
---
- **MCP:** `bacnet_write` refuses a `reason` over 200 characters, and
  `bacnet_revert` more than 100 `entries`, as their schemas say, before
  anything is read or asked (#2969).
