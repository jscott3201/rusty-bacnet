---
section: Fixed
---
- **Breaking (Rust API):** `GpioDirectionPort` turns the RS-485 driver off
  when dropped with a frame pending, after a failed drain once the frame
  can have left, and when a write or drain hangs past its time limit; its
  constructors take the line's baud rate for that (#2970).
