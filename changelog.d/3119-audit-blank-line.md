---
section: Fixed
---
- Two front ends writing to a profile's audit log at once no longer leave a blank line in it: each takes an OS
  lock on `audit.lock` beside the log while it appends, and the log itself stays readable throughout
  (#3119).
