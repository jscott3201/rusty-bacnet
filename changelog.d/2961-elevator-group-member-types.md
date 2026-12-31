---
section: Changed
---
- **Breaking (Rust API):** an Elevator Group takes only Lifts and Escalators
  as members: `ElevatorGroupObject::add_member` returns a `Result` and
  refuses any other object type (#2961).
