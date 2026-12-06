---
section: Migration notes
---
- **Elevator Group lift rows (#2961):** Group_Mode, Landing_Calls and
  Landing_Call_Control are served only while a Lift is among the group's
  members: add one with `ElevatorGroupObject::add_member`, or in Python with
  `add_elevator_group(..., members=[...])`. A Schedule's Event_State is gone;
  read Status_Flags instead.
