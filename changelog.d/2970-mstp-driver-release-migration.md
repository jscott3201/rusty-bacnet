---
section: Migration notes
---
- **GPIO direction control (Rust API, #2970):** pass the line's baud rate,
  the one the inner serial port was opened at, to `GpioDirectionPort::new`
  and `GpioDirectionPort::with_post_tx_delay`, after `active_high` (and
  before `post_tx_delay_us`). See
  [GPIO direction control](docs/rust-api.md#gpio-direction-control-rs-485-hats).
