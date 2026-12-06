---
section: Fixed
---
- **Breaking (Rust API):** `GpioDirectionPort` turns the RS-485 driver off
  when it drops with a frame pending, as an MS/TP stop or abort does, and
  after a failed drain once the frame can have left the line; its
  constructors take the line's baud rate for that (#2970).
