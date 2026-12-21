---
section: Added
---
- Request records (#3149): a `BACnetClient` builder's `request_records` hands a sink one record per
  request as it ends (station, service, invoke ID, sizes, timings, outcome, never service data), the
  client's own requests included. `bacnet-ops` adds the caller's `Account` and limits wait.
