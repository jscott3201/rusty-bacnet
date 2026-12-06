---
section: Migration notes
---
- **Elevator Group members (Rust API, #2961):**
  `ElevatorGroupObject::add_member` returns `Result` and refuses an object
  other than a Lift or Escalator with VALUE_OUT_OF_RANGE; handle or propagate
  the error. Python's `add_elevator_group` raises `BacnetProtocolError` for
  such a member and registers nothing.
