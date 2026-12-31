---
section: Migration notes
---
- **Reporting counters (Rust API, #2999):** call `Reporter::take_counters`
  regularly and add each take to your own totals; `counters` only looks. Read
  the live subscriptions from `Reporter::table().len()` or `CovTable::len()`;
  `notifications_throttled_peer` is only in the server's type. For the result
  of `BACnetServer::cov_counters`, import `CovCounters` from
  `bacnet_server::cov`.
