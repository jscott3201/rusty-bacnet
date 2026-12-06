---
section: Fixed
---
- `TokioSerialPort::enable_kernel_rs485` reads the port's RS-485 settings
  first and writes them back when setting them fails or reads back
  different, so a failed setup no longer leaves the port half changed
  (#2970).
