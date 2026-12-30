---
section: Migration notes
---
- **Renewals under request limits (Rust API, #3241):** replace
  `with_renewal_gate(limits.gate(&device))` by
  `with_renewal_turns(limits.renewals(&device))`, or implement `RenewalTurns`
  over a gate of your own. A host that took `RequestLimits::gate` to keep its
  own requests to one at a time takes `limits.turn(&device).await?` for each,
  which also waits for a place at the rates.
