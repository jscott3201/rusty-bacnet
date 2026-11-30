---
section: Fixed
---
- A server that no request reaches no longer grows by about 184 bytes with
  every local write (`set_present_value_local`, `write_local` and the other
  `*_local` calls), which kept each write's finished task until a datagram
  arrived (#2867).
