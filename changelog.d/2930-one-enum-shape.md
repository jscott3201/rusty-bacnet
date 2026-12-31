---
section: Changed
---
- **Breaking (Python API):** all 21 enumerations are `enum.IntEnum` classes. `ObjectType`, `PropertyIdentifier`,
  `EventState` and 12 more weren't ints, so an enumerated value read from a device never equalled the member that names
  it (#2930).
