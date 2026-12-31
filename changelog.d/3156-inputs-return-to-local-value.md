---
section: Changed
---
- **Breaking (behaviour):** an Analog, Binary or Multi-state Input out of
  service keeps its application's updates instead of refusing them, and returns
  to the latest one (#3156). A value set then through the Rust object's own
  `set_present_value` counts as simulated, and the return replaces it.
