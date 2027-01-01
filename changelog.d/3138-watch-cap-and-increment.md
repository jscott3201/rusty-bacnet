---
section: Added
---
- **Rust API:** a watch can cap the points of one device it subscribes
  (`WatchOptions::max_subscriptions`), ranked by a priority each point may
  carry, and poll the rest. A point may carry its own COV increment, sent by
  SubscribeCOVProperty (`watch::PointOptions`) (#3138).
