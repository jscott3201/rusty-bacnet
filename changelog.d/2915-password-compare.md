---
section: Security
---
- The server compares DeviceCommunicationControl and ReinitializeDevice
  passwords with the `subtle` crate, over fixed-size buffers, so a
  requester can no longer time the configured password's length (#2915).
