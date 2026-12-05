---
section: Changed
---
- A server encodes each ReadPropertyMultiple result straight into its reply,
  without four buffers per result row, looks each object up once for all its
  rows and checks each value once; a client decodes the values without
  copying them (#2918).
