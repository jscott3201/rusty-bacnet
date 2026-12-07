---
section: Migration notes
---
- **Command priority errors (Rust API, #2995):** `Priority::new`, its
  `FromStr` and `TryFrom<u8>`, and `write::one_priority` return
  `bacnet_ops::error::ParseError` (`what`, `input`, `reason`), not `OpsError`.
  `?` into `OpsError` and the shown text are unchanged. `?` into your own
  error with only `From<OpsError>`, or a `Result<Priority, OpsError>`
  annotation, no longer compiles: add `.map_err(OpsError::from)` or a
  `From<ParseError>`. A match on `OpsError::Parse` reads `ParseError`'s
  fields.
