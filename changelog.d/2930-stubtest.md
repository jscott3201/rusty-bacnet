---
section: Changed
---
- **Python API:** CI checks `rusty_bacnet.pyi` against the module with
  mypy's stubtest (#2930). The stub now declares constructors as `__new__`,
  marks the classes `@final` and the stub-only dicts `@type_check_only`, and
  gives `IntEnum` members their values.
