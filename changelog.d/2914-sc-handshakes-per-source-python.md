---
section: Added
---
- **Python API:** `ScHub` takes `max_handshakes_per_source` (default 8,
  applied once half of `max_handshakes` are pending), and `status()` reports
  it and counts refusals in `outcomes["source_handshake_accept_drops"]`
  (#2914).
