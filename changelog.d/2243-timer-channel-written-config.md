---
section: Added
---
- Timers and Channels built `with_persistence` keep the configuration a peer
  writes (a Timer's Default_Timeout too) across a restart, refusing a write
  they can't save; a saved part wins over its setter until
  `clear_written_config`, and one outside a since-narrowed range is dropped
  (#2243, #2312).
