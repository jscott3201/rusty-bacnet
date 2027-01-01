---
section: Migration notes
---
- **ReinitializeDevice password (Rust API, Python API, #2617):** a
  `reinit_password` now needs `on_reinitialize`, or the start fails with
  `Error::InvalidConfig` (`BacnetError` in Python; 0.16's endpoint classes
  raised `ValueError` at construction). Add the handler, or drop the
  password: without a handler every ReinitializeDevice is refused anyway.
