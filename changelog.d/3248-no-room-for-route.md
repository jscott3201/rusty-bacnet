---
section: Added
---
- `OpsError::NoRoomForRoute` says that a routed address has no route because the full discovery table may have dropped its device's answer, and `bacnet_ops::Client::answer_dropped_recently` tells such a miss from a silent station (#3248).
