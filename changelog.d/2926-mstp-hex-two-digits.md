---
section: Fixed
---
- An MS/TP target's hex form takes exactly two digits, as the CLI docs write
  it: `mstp:0x5` and `mstp:0x005` were read as station 5 and are now
  refused; write `mstp:5` or `mstp:0x05` (#2926).
