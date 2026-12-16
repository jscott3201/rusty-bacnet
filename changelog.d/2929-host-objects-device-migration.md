---
section: Migration notes
---
- **Device authority (Rust API, #2929):** import
  `bacnet_objects::host::DeviceRuntime` for `DeviceAuthority`'s
  `set_apdu_timing`, `validate_audit_recipient_installation`,
  `install_audit_recipient`, `uninstall_audit_recipient`,
  `write_audit_recipient`, `written_zone`, `has_storage`, `stage_zone_reset`,
  `reset_written_zone` and `release_staged`.
