---
section: Changed
---
- **Breaking (Rust API, Python API):** properties 64 and 169 to 172 take
  the MS/TP role names of Addendum 135-2020ce (`MAX_MANAGER`, `SUBORDINATE`
  for `SLAVE`). A property, unit or Network Port command typed by an old
  name is refused with the new one in the error (#2848).
