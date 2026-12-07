---
section: Fixed
---
- A second `start` on a running BACnet/SC transport is refused before it
  replaces the connection and admission state, so later sends and
  receives keep working (#2637).
