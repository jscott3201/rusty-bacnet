---
section: Security
---
- The server caps the segmented responses under way to one peer (8 by
  default), so a peer that never acknowledges a segment can't hold every
  segmented sender and have others' replies aborted (#2913). As with the
  other per-peer quotas, spoofed identities can still fill the total of 128.
