---
section: Added
---
- **Python API:** `share_port_by_address=True` takes `port=0` with an explicit
  `interface`: the client, server or endpoint opens a free port on that
  interface alone, which `local_address()` reports (#3153).
