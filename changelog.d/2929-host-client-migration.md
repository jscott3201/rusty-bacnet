---
section: Migration notes
---
- **Host modules, client and test hooks (Rust API, #2929):**
  `SourceAuditor`, `AuditedRequest`, `AuditTarget` and `AuditedOutcome` moved
  from `bacnet_client::client` to `bacnet_client::host`, and
  `BACnetClient::start_on_audited_seat` is a method of its `NodeClient`.
  `ObjectDatabase::lighting_blink_count_internal` (feature `test-support`) is
  `lighting_blink_count`.
