---
section: Added
---
- **Breaking (Rust API):** a watch can read each subscribed point again at an interval, in its device's polls, to find a device that stopped notifying: after a confirming read the point is polled with `Why::Silent` and subscribed again after a wait (#3137). Updates may come `Via::Check`.
