---
section: Security
---
- On Windows, MCP was served from a profile workspace whose access list let
  another user read or change new files in it through an inherit-only entry.
  Such a workspace is now refused, as one with a direct entry was (#2969).
