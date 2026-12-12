---
section: Fixed
---
- An MS/TP target's hex form takes one or two digits, as `mstp:0x5` and
  `mstp:0x05`: `mstp:0x005` and longer runs of leading zeros were read as a
  station and are now refused (#2926).
