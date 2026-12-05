---
section: Migration notes
---
- **Typed errors (Rust API, #1833):** `Error::Encoding` and
  `Error::OutOfRange` are gone, so an arm on either no longer compiles. Match
  the kind: `State(Lifecycle::..)` (`NotRunning`, `Stopping`, `Closed`),
  `InvalidConfig`, `InvalidArgument`, `Unsupported`, `LimitReached`,
  `RequestCutOff`, `SendTooLong`, `Transport`, `Persistence`, and the codecs'
  `Encode`, `Decoding` and `Range`; the text stays, unprefixed. Build one with
  `Error::invalid_config(label)` and its siblings, or `Refusal::text`.
