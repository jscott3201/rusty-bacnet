---
section: Changed
---
- **Breaking (Rust API):** the `Debug` output of
  `DeviceCommunicationControlRequest` and `ReinitializeDeviceRequest` shows
  whether a password is present, never its text, so a debug log of a
  decoded request no longer prints it (#2915).
