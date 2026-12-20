---
section: Fixed
---
- An I-Am claiming a Max APDU Length Accepted below 50 octets no longer takes a usable value from the row at its address, its own device's or another's, so one wrong or forged I-Am can't stop the requests to a working device; the client counts such I-Ams (#3159).
