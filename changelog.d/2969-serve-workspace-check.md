---
section: Security
---
- `bacnet mcp serve` and `authorize` used an existing profile workspace
  unchecked. They now refuse a symbolic link, another user's directory or, on
  Windows, one open to others, and say what to change; your own looser one is
  narrowed to 0700 (#2969).
