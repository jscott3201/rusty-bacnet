---
section: Migration notes
---
- **Client and server by link (Python API, #2930):** `BACnetClient(transport="sc", sc_hub=...)` is `BACnetClient.sc(hub=...)`: link keywords lose `sc_`, `mstp_` and `ipv6_`, and `transport="router", router=r` is `.router(r)`. All but a server's `device_instance` and `.router`'s router is by keyword. On `.ipv6`, `interface` is required: pass `"::"` for the old default. [All rows](docs/python-api.md#migration-bacnetclient-and-bacnetserver-by-link-2930).
