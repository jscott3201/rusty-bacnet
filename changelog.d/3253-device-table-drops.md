---
section: Added
---
- `BACnetClient::device_table_drops` and the same on `bacnet_ops::Client` count the I-Ams dropped because the discovery table had no room. If the count moved during a scan, the scan missed something, even if the table was full only for a moment (#3253).
