---
section: Fixed
---
- **CI:** the fuzz jobs keep each target's corpus as a 90-day artifact
  (#2851). The corpora were cache entries, which the repository's cache
  limit evicted between scheduled runs, so targets started from their seeds.
