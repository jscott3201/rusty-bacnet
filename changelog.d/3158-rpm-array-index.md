---
section: Fixed
---
- `Device::read_many`, the watch hub and `raw::rpm_rows` give a value a
  device answers by ReadPropertyMultiple only for the object, property and
  array index it answers: an element left out or out of order is no longer
  read as another's (#3158).
