---
section: Migration notes
---
- **Placement by instance (Rust API, #3268):** pass `Client::confirm_among`
  the network as its second argument (`None` for a bare instance), and all
  claims that the discovery table has there: another one makes it
  `Ambiguous`. Take `at` from the `RevertTo` that `revert_address` returns.
  `Placement` can no longer be built by hand.
