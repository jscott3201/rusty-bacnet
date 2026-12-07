---
section: Changed
---
- `BACnetClient::stop` takes `&self`, so a shared client stops while
  others hold it. A request made after the stop starts is refused as
  closed; one under way ends cut off or with the link's stopped error.
  The TUI and `bacnet mcp serve` always stop it; a Python stop ignores
  stray references (#2637).
