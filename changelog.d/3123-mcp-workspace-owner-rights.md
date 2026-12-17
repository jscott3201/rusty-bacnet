---
section: Fixed
---
- On Windows, MCP serves from a profile workspace with an OWNER RIGHTS entry, as a directory Python makes private
  has: it grants only the owner, who must already be you, SYSTEM or Administrators (#3123).
