---
section: Changed
---
- **Breaking (Rust API):** a node's build refuses `max_apdu_length()` beside `device()`, whose identity sets the
  largest APDU, and a silent client's below 50, which its start refused before (#2617).
