---
section: Changed
---
- The CLI's and TUI's address columns write an Ethernet MAC in colon hex,
  not `ip:port`, and a MAC of the wrong length as `0x` and hex, which no
  target takes: before, such a MAC was colon hex, and a short one read back
  as another target (#2926).
