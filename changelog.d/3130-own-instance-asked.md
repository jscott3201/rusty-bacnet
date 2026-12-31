---
section: Security
---
- `file-write` and `delete-object` ask a device for its own instance before
  a person confirms, and send nothing when it isn't the one a discovery
  table gave: a false I-Am could get a certificate's File past the check
  (#3130).
