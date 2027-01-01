---
section: Fixed
---
- A watch no longer gives up healthy points at an address as `moved`, without
  asking the device there, because another address claims that device's
  instance after a point of an earlier device at the address was given up
  (#2833).
