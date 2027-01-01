---
section: Migration notes
---
- **Request limits (Rust API, #3188, #3231):** `RequestLimits::turn` returns
  `Result<Turn, TogetherError>`: add `?`, which converts into `OpsError` and
  `Error`. For `limits.slot(network)` before a later request of one `Turn`,
  write `turn = limits.again(turn).await?`; for `slot` or `acquire` before a
  request to no single device, `limits.without_turn(network).await?`. A task
  that holds a `Turn` for a device behind a router and takes one for another
  there waits for ever: drop the first.
