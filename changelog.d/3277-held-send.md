---
section: Fixed
---
- A held send no longer fails a segmented request whose next segment came in
  time, at the server and the client (#3277). New for it:
  `SegmentedRequests::resume`, `forget_due` and `make_room`,
  `ApduReceiver::len`, `is_empty` and `try_recv_counted`.
