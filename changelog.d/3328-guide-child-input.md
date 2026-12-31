---
section: Fixed
---
- The integration tests' guide helper no longer ends a child's input when its
  owner goes away, so the child is always killed instead of sometimes stopping
  by itself with success (#3328).
