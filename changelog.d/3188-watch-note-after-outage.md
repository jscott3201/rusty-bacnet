---
section: Fixed
---
- A polled point that is read again after an outage no longer keeps the outage's
  note (`watch::hub::Snapshot::note`, `note` in MCP): it says why the point is
  polled again (#3188).
