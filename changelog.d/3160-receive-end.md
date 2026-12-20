---
section: Added
---
- A client tells its host when its receive side ends without a stop (`BACnetClient::receive_end` and `receive_ended`, also on `bacnet_ops::Client`); its open and later requests then fail at once with `Error::ReceiveEnded`, not at their timeouts (#3160).
