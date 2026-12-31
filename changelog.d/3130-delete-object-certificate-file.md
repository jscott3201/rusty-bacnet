---
section: Security
---
- `bacnet delete-object` deleted any File, a BACnet/SC port's certificate
  included. It now asks the device which instance it is and refuses a File
  that one of its ports names; when the ports can't be read, only a person at
  a terminal can delete it, with `--profile` (#3130).
