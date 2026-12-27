---
section: Fixed
---
- The client now acknowledges a segmented answer's first segment at once.
  With a proposed window above one it left the device waiting for a timeout,
  or the read failed. The window it states is always 1 to 127 (#3256). By
  Andrew Rodgers, ACE IoT Solutions.
