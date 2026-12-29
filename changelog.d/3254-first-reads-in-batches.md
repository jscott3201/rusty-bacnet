---
section: Changed
---
- `bacnet-ops`: the first reads of watched points that are only polled share ReadPropertyMultiple requests, as many points in each as in a poll, where each point had a request of its own. A silent point among them holds up the others for less time (#3254).
