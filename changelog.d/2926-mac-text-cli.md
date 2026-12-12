---
section: Changed
---
- The CLI's and TUI's address columns write an Ethernet MAC in colon hex,
  not `ip:port`, and a MAC of the wrong length as `0x` and hex, which no
  target takes: a 3-octet MAC on SC was `bip6:0x…`, and a short one colon
  hex that read back as another target (#2926).
