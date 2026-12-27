---
section: Fixed
---
- A station that fills the client's discovery table (4,096 addresses) no longer stops lookups of a device by its instance: 1,024 more rows are kept for answers to a Who-Is for one instance. A Who-Is for a range still finds no new device then (#2833).
