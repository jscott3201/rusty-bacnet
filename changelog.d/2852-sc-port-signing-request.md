---
section: Added
---
- At protocol revision 24 a BACnet/SC port's signing request File holds a
  request signed with the key its link uses, made at start and again when an
  operational certificate goes into effect. A start with a key that can't sign
  one is refused (#2852).
