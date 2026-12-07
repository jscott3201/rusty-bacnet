---
section: Changed
---
- **Breaking (Rust API):** `ScOption` is built with `ScOption::new`, which
  refuses a type outside 1 to 31 and data over 65,535 octets; its fields
  are private. `encode_sc_message` wrote a malformed message for such an
  option before (#2919).
