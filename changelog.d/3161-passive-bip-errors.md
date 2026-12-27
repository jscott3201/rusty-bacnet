---
section: Changed
---
- **Rust API:** on Windows, `PassiveBip::recv_from` returns the system's own error for a datagram too large for the buffer, or for a report about an earlier one, and no longer `InvalidData` (#3161).
