---
section: Security
---
- `bacnet_types::text::HIDDEN` holds every default-ignorable code point,
  U+2065 and the unassigned ones from U+E0080 to U+E0FFF included, so the
  screens, MCP envelopes and shown strings no longer pass them through
  unseen (#2993).
