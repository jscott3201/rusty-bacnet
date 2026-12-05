---
section: Added
---
- **Python API:** a watch of a handle made from an instance follows its device
  to a new address (`Watch.follows`, `WatchUpdate.instance`,
  `WatchUpdate.moved`: a `WatchMove` with `from_`, `to`, `timestamp`,
  `count`); a write through such a handle not confirmed there raises
  `BacnetLookupError` (#2795).
