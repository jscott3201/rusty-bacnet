---
section: Fixed
---
- A B/IP or B/IPv6 read that a signal interrupts is read again instead of
  ending the transport's receive side, and counts no dropped datagram; a
  B/IPv6 VMAC probe no longer fails or ends early on one (#3166).
