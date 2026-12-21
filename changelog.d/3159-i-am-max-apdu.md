---
section: Fixed
---
- An I-Am claiming a Max APDU Length Accepted below 50 octets no longer takes a usable value from its own device's row or another's, so one wrong or forged I-Am can't stop requests to a working device; `below_minimum_max_apdu_i_ams()` on `BACnetClient` and `bacnet_ops::Client` counts them (#3159).
