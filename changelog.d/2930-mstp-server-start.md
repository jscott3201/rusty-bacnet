---
section: Fixed
---
- **Python API:** a `BACnetServer` on MS/TP starts on Linux. In 0.16.0 its `start()` panicked (`PanicException`: no
  reactor running) as soon as the serial port opened, so no Python MS/TP server could run there (#2930).
