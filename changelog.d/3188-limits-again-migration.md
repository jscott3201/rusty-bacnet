---
section: Migration notes
---
- **Request limits (Rust API, #3188):** a caller that holds a `Turn` for several
  requests and took `limits.slot(network)` before each later one writes
  `turn = limits.again(turn).await?`. One that used `slot` or `acquire` for a
  request to no single device, such as a Who-Is, writes
  `limits.without_turn(network).await?`. While a task holds a `Turn` for a
  device behind a router it must take none for another on that network: it
  would wait for itself.
