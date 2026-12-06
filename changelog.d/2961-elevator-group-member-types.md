---
section: Changed
---
- **Breaking (Rust API):** An Elevator Group takes only Lifts and Escalators as
  members: `ElevatorGroupObject::add_member` refuses any other object type, and
  so does Python's `add_elevator_group(members=...)` (#2961).
