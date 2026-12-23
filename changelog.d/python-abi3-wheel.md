---
section: Changed
---
- **Python packaging:** each platform has one wheel, `cp311-abi3`, for CPython
  3.11 and every later version, in place of one per version. `WritePolicy`'s
  class attributes can now be reassigned; its instances are still frozen and
  what they refuse is unchanged.
