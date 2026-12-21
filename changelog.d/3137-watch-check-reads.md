---
section: Added
---
- **Breaking (Rust API):** a watch can read each subscribed point again at a set interval, batched with its device's polls, to find a device that stopped notifying: the point is polled with `Why::Silent` and subscribed again after a backoff (#3137). Updates may come `Via::Check`.
