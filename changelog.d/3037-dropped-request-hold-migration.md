---
section: Migration notes
---
- **Dropped requests (#3037):** a dropped request's invoke ID is held in
  the client's one pool for every device (256, or a seated client's
  share), so dropping more than about that many per APDU timeout (30 to 40
  a second at the default 6 s, as with a 1 s caller timeout around 37 or
  more requests at once) gets an immediate "invoke IDs exhausted" refusal.
  Set the APDU timeout to what the devices need instead; per-device holds
  are #3051.
