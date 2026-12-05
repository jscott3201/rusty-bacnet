---
section: Security
---
- **Wire:** wrong DeviceCommunicationControl and ReinitializeDevice passwords
  are throttled per source and server-wide: a source out of guesses gets the
  wrong-password error even for the right one until a guess returns. Default:
  5 per source, then one a minute; 50 per server, then one per 6 s (#2915).
