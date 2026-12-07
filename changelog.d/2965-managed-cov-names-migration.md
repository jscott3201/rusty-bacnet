---
section: Migration notes
---
- **Managed COV names (Rust API, #2965):** rename `ManagedCOVSubscription`,
  `ManagedCOVSubscriptionOptions` and `ManagedCOVSubscriptionEvent` to
  `ManagedCovSubscription`, `ManagedCovSubscriptionOptions` and
  `ManagedCovSubscriptionEvent`; nothing else about them changed, and no
  old name is kept. `BACnetCOVSubscription`, `SubscribeCOVRequest` and
  `ReceivedCOVNotification` keep their capitals: they spell the standard's
  own names.
