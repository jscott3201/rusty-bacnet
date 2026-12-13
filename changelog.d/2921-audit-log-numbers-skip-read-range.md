---
section: Migration notes
---
- **Audit Log record numbers (#2921):** a record storage failed to keep spends its number, so numbers can skip
  after a storage failure, and a ReadRange by sequence number that starts at a skipped number returns no items.
  A client reading on from a number it kept should start again from the last number it read, read by time, or
  use AuditLogQuery.
