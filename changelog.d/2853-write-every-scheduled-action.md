---
section: Added
---
- **Wire:** A Schedule in a device claiming protocol revision 24 serves the
  writable Write_Every_Scheduled_Action (FALSE unless set); TRUE writes the
  references at every scheduled action, clock changes included. Python's
  `add_schedule` takes it as `write_every_scheduled_action` (#2853).
