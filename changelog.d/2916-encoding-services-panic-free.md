---
section: Changed
---
- The tag, value and APDU codecs in `bacnet-encoding` and the service
  codecs in `bacnet-services` refuse unchecked indexing, `unwrap`, `expect`
  and `panic!` at lint time, as the wire codecs do; every decoder keeps its
  answers and errors (#2916).
