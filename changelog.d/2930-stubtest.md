---
section: Changed
---
- **Python API:** the type stub follows the module more closely: constructors
  are declared as `__new__`, classes are marked `@final`, stub-only dicts
  `@type_check_only`, and `IntEnum` members have their values (#2930).
