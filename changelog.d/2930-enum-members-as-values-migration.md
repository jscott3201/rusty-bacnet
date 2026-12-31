---
section: Migration notes
---
- **Enum members as values to write (Python API, #2930):** `Device.write` and `preview_write` take a member of any of the 21 enumerations as `value=` and write its number, whatever its class: `ObjectType.DEVICE` for a `units` property is unit 8. For 15 of them it was a `TypeError`. Pass the value's text (`"degrees-celsius"`), which is read for the property's datatype; `PropertyValue.enumerated(member)` checks no class either.
