---
section: Security
---
- The server caps the segmented responses under way to one peer (8 by
  default), so a peer that never acknowledges a segment can no longer hold
  every segmented sender and have other clients' segmented replies aborted
  (#2913).
