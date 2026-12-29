---
section: Changed
---
- `bacnet-ops`: the first reads of watched points that are only polled share ReadPropertyMultiple requests, as many points in each as in a poll. A silent point among them holds up the others for less time. A device that never answered is reported later: after 54 s by default, not 30 s (#3254).
