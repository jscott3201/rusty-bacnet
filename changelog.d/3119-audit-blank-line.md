---
section: Fixed
---
- Two front ends writing to a profile's audit log at once no longer leave a blank line in it: each appends
  under an OS lock on `audit.lock`, waiting at most five seconds for another's hold before refusing the
  write, and the log stays readable (#3119).
