---
section: Migration notes
---
- **A node declaration in a running server's PICS (#2855):** the server's
  own node configuration now carries its hub check, so a `PicsScTls::node`
  declaration is compared with that too. One taken from
  `ScTlsAlgorithms::for_policy` carries none and was already refused for
  its missing signing scheme; the refusal now names the hub check as well.
  Leave the declaration out, or take it from the node configuration's
  `algorithms()`.
