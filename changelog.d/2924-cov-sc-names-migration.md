---
section: Migration notes
---
- **COV type names (Rust API, #2924):** rename each `COV` prefix to `Cov`,
  for example `COVNotificationRequest` to `CovNotificationRequest` and
  `COVReference` to `CovReference`; nothing else about the types changed.
  The Python names were already `Cov*`.
