---
section: Added
---
- **Breaking (Rust API):** a watch can cap the points of one device it subscribes, ranking them by a priority each point may carry and polling the rest, and a point may carry its own COV increment, sent by SubscribeCOVProperty (#3138). `WatchOptions` gains `max_subscriptions`.
