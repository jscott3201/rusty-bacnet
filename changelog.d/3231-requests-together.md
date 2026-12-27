---
section: Added
---
- `Device::together` keeps a read, a write and a read back to one device together: none of the client's other requests goes between them, and they go ahead of the polls that wait, within the request rates (#3231). `RequestLimits::together` is the same for a front end without a `Client`.
