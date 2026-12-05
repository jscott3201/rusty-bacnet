---
section: Changed
---
- The NPDU, B/IP and MS/TP codecs, the router core and the BACnet/SC and
  Ethernet frame decoders now refuse unchecked indexing, `unwrap`, `expect`
  and `panic!` at lint time, so no received frame can make them panic
  (#2916).
