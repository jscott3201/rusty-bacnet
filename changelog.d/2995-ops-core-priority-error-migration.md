---
section: Migration notes
---
- **Command priority errors (Rust API, #2995):** `Priority::new`,
  `"8".parse::<Priority>()`, `Priority::try_from` and `write::one_priority`
  return `bacnet_ops::error::ParseError` (fields `what`, `input`, `reason`)
  where they returned `OpsError`. Code that uses `?` into `OpsError` or prints
  the error needs no change; code that matched `OpsError::Parse { .. }` on
  their result reads the fields of `ParseError`, or converts with
  `OpsError::from`.
