---
section: Changed
---
- `Client::rpm_limit` also reports a limit learnt from requests a device left
  unanswered, not only from its refusals. That one ends an hour later unless a
  larger request goes unanswered again (#3188).
