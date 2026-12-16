---
section: Migration notes
---
- **Host modules, Audit (Rust API, #2929):** the Audit runtime's types moved
  from `audit` and `device` to `bacnet_objects::host`. `status_internal` and
  the like are methods of its traits `AuditReporterState`,
  `AuditReporterRuntime`, `AuditPolicyResolution` and `DeviceRuntime`.
  `monitors_object_internal` is `configuration().monitors(target)`, and
  `reports_write_internal` goes through `effective(..).reports(..)`.
