---
section: Fixed
---
- **Python API:** a `BACnetNode` start refuses `reinit_password` without `on_reinitialize` before it dials a hub or opens a serial port, a silent node refuses a `max_apdu` under 50 when it is made, and a start that `close()` cancelled says "node startup cancelled by close" (#2617).
