---
section: Added
---
- `ManagedCovSubscription::stop_renewing` lets no renewal begin any more: one
  that waits for its turn gives it up, and one that is out has its answer. A
  watch does so as it lets go of a point, and cancels its subscription the way
  of the device's last answer to anything (#3241).
