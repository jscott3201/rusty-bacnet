---
section: Changed
---
- **Breaking (Rust API):** `ResolvedEnum` gains `BinaryLightingPV`,
  `DoorValue` and `ShedState`, which a caller that knows the object type
  builds, and `ResolvedEnum::value_name` names another value of a resolved
  value's enumeration (#3046).
