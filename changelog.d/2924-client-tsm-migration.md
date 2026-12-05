---
section: Migration notes
---
- **Client TSM (Rust API, #2924):** code that built a `Tsm` itself, or took
  invoke IDs from one, sends its requests through `BACnetClient`'s own
  request methods. They lease each invoke ID from the node's coordinator, as
  they did in 0.15.0, so a running client's behaviour does not change.
