---
section: Migration notes
---
- **Runs and staging (Rust API, #2929):** `CommandRun`, `RunPlan`,
  `WriteFailure`, `ChannelDistribution`, `ChannelMember`,
  `StagingWritePlan`, `StagingTargetWrite` and the enrollment-summary
  projection moved to `bacnet_objects::host`;
  `resolve_enrollment_summary_class_internal` is
  `host::resolve_enrollment_summary_class`, and `CreationOnly::initialize`
  is `host::InitialValues::initialize`.
