---
section: Migration notes
---
- **Endpoint node names (Rust API, #2617):** import from `bacnet_endpoint::node` instead of
  `bacnet_endpoint::session`, or from the crate root; match `NodeExit` where `Node::stop()` returned `SessionExit`;
  name `ClassifierCounters` where `Node::policy_counters()` returned `PolicyCountersSnapshot`.
