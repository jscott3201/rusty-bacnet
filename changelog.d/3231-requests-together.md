---
section: Added
---
- **Rust API:** `Device::together` keeps a read, a write and a read back to
  one device together: none of the client's other requests goes between, and
  polls keep half of the request rate. `RequestLimits::together` does it
  without a `Client`; `Error::Together` is one not sent (#3231, #3270).
