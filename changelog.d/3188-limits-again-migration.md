---
section: Migration notes
---
- **Request limits (Rust API, #3188):** a caller that holds a `Turn` for several
  requests and took `limits.slot(network)` before each later one writes
  `turn = limits.again(turn).await?`. One that used `slot` or `acquire` for a
  request to no single device, such as a Who-Is, writes
  `limits.without_turn(network).await?`. A task that holds a `Turn` for a
  device behind a router and takes one for another device on that network waits
  for ever: drop the first, or use `again` for the same device.
