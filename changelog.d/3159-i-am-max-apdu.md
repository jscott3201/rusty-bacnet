---
section: Fixed
---
- An I-Am claiming a Max APDU Length Accepted below 50 octets no longer replaces a usable value in the device's row, so one wrong or forged I-Am can't stop the requests to a working device; `BACnetClient::below_minimum_max_apdu_i_ams` counts such I-Ams (#3159).
