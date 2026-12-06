---
section: Migration notes
---
- **GPIO direction control (Rust API, #2970):** pass the line's baud rate
  to `GpioDirectionPort::new` and `GpioDirectionPort::with_post_tx_delay`,
  after `active_high` (and before `post_tx_delay_us`). It must be the rate
  the inner serial port was opened at; nothing checks that yet (#2989). See
  [GPIO direction control](docs/rust-api.md#gpio-direction-control-rs-485-hats).
