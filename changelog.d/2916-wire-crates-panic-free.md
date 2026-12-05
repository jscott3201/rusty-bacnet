---
section: Changed
---
- The NPDU, B/IP and MS/TP codecs, the router core and the BACnet/SC and
  Ethernet frame decoders refuse unchecked indexing, `unwrap`, `expect`
  and `panic!` at lint time; the B/IP codec and the two transport decoders
  also refuse arithmetic that can overflow (#2916).
