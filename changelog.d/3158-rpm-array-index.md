---
section: Fixed
---
- A value a device answers by ReadPropertyMultiple is given only for the
  object, property and array index it names. An element left out or out of
  order was shown as another's value, in `Device::read_many`, watches and
  `raw::rpm_rows` (#3158).
