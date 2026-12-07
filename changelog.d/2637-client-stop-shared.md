---
section: Changed
---
- `BACnetClient::stop` takes `&self`, so a client shared behind an `Arc`
  stops while others hold it; a confirmed request is then refused as
  closed, and one waiting ends cut off. The TUI and `bacnet mcp serve`
  always stop it, and a Python client's stop no longer fails
  on a stray reference (#2637).
