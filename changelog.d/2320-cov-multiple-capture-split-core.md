---
section: Added
---
- `bacnet-device-core`'s `cov-multiple` feature (on with `std`) holds
  SubscribeCOVPropertyMultiple: the service, timestamped histories
  (`cov::timed`) and their capture, the split to the subscriber's APDU size
  and what a fanout reports (`cov::multiple_report`); `bacnet-server` runs on
  it (#2320).
