---
section: Changed
---
- **Breaking (Python API):** a device that cannot be placed raises the new
  `BacnetLookupError`, a `BacnetError` and a `LookupError`, where the typed
  `_from_device` and `_to_device` calls raised a bare `BacnetError`;
  `BacnetAmbiguousDeviceError` (two claimants) is its subclass (#1833, #2561).
