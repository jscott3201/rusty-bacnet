---
section: Fixed
---
- `BACnetClient::add_device` and `add_routed_device` (Python `add_device`) can now fail: a full discovery table refuses a new address with `Error::LimitReached`, where they returned `Ok` and stored nothing. A routed address looked up in vain names the full table (#3248).
