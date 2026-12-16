---
section: Migration notes
---
- **Audit Reporter methods (Rust API, #2929):** import
  `host::AuditReporterState` for `status`, `confirmed`, `configuration` and
  `captures_changes` (each was `*_internal`), and
  `host::AuditPolicyResolution` for `effective` (was `effective_internal`).
  `monitors_object_internal(oid)` is `configuration().monitors(oid)`, and
  `monitors_unassigned_create_internal(kind)` is
  `configuration().monitors_unassigned(kind)`.
