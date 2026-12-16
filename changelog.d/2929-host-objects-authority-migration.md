---
section: Migration notes
---
- **Audit Reporter authority (Rust API, #2929):** import
  `bacnet_objects::host::AuditReporterRuntime` for `AuditReporterAuthority`'s
  `with_source_owner`, `install`, `uninstall` and `write_property`. Its
  `write_description` is crate-only: write Description through
  `write_property`, which takes the property before the value.
