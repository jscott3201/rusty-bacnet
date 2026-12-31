---
section: Migration notes
---
- **Enum values (Python API, #2930):** `from_raw` raises `ValueError` out of range (was `OverflowError`) and for something that isn't a number (was `TypeError`), but takes `8.0`; and an unnamed value's repr is `ObjectType(200)`. An argument that names an enum still takes only a member of its class. [All rows](docs/python-api.md#migration-one-enum-shape-2930).
