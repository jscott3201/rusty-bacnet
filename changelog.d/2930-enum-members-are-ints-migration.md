---
section: Migration notes
---
- **Enum members are ints (Python API, #2930):** three changes raise no error. `str(ObjectType.DEVICE)` and an f-string give `8`: use `.name` or `!r`. A member with number 0 is false (`ObjectType.ANALOG_INPUT`, `EventState.NORMAL`, `EnableDisable.ENABLE`): test `is not None`. Members of different classes are equal when their numbers are, so don't mix classes as keys of one dict or set. In an audit mask write `(1 << a) | (1 << b)`: `a | b` joins the two numbers.
