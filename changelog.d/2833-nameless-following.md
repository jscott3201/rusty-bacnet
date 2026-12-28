---
section: Fixed
---
- A watch that follows a device takes no values from an address whose device
  last answered the question of its instance without one, whatever was lost
  since: the point waits as `unconfirmed`, looks for its device elsewhere too,
  and starts once the device names itself (#2833).
