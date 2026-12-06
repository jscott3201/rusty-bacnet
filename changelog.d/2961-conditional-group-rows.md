---
section: Changed
---
- **Breaking (wire):** A Schedule no longer serves Event_State, which only an
  object with intrinsic reporting has, and an Elevator Group serves Group_Mode,
  Landing_Calls and Landing_Call_Control only while a Lift is among its
  members. Python's `add_elevator_group` takes the `members` (#2961).
