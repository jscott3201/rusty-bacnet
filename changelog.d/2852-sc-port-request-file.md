---
section: Added
---
- At protocol revision 24 a BACnet/SC port's signing request File holds a
  request made at start, and again when an operational certificate goes into
  effect. If that one can't be made, the certificate stays in effect and the
  File keeps the request before it, with a warning logged (#2852).
