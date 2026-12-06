---
section: Fixed
---
- `GpioDirectionPort` over an inner serial port without a drain times each
  frame by its wire time and returns `Ok`, instead of failing every write
  (#2970).
