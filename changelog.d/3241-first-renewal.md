---
section: Added
---
- **Rust API:** a managed COV subscription's first renewal can have a time of
  its own, sooner than the margin says
  (`ManagedCovSubscriptionOptions::with_first_renewal_after`), and
  `ManagedCovSubscription::stop_renewing` lets no renewal begin any more
  (#3241).
