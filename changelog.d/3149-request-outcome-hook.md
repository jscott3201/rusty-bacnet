---
section: Added
---
- **Rust API:** a `BACnetClient` builder's `request_records` hands a sink one
  record per request as it ends: station, service, sizes, timings and outcome,
  never service data. A watch's polls and check reads name their origin,
  `Origin::WatchPoll` or `Origin::WatchCheck` (#3149, #3164).
