---
section: Migration notes
---
- **Endpoint node names (Rust API, #2617):** import from the crate root or
  `bacnet_endpoint::node`, not `bacnet_endpoint::session`; match `NodeExit`
  from `Node::stop()` where `EndpointSession::stop()` returned
  `SessionExit`; name `ClassifierCounters` where `policy_counters()`
  returned `PolicyCountersSnapshot`. The endpoint's error texts say "node"
  where they said "session": update code that matches on them.
