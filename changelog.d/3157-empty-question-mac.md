---
section: Fixed
---
- **Rust API:** `what_is_network_number` refuses an empty destination MAC, as
  every other request to one station does, instead of sending to it (#3157).
