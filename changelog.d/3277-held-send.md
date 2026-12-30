---
section: Fixed
---
- A held send no longer fails a segmented request whose next segment came in
  time, at the server and the client (#3277). New for it:
  `SegmentedRequests::resume` and `forget_due` (`bacnet-endpoint-core`),
  `ApduReceiver::len` and `is_empty` (`bacnet-network`).
