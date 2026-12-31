---
section: Security
---
- Some invisible characters (U+2065, and the unassigned ones from U+E0080 to
  U+E0FFF) passed through the screens and MCP text unseen.
  `bacnet_types::text::HIDDEN` now holds every default-ignorable code point
  (#2993).
