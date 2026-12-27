---
section: Fixed
---
- A station that fills the client's discovery table (4,096 addresses) no longer stops lookups by instance: 1,024 more rows are kept for their answers, not for a Who-Is for a range. A device that doesn't answer is `UnknownDevice` then, not `TableFull` (#2833).
