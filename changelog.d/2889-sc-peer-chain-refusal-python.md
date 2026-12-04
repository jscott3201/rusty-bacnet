---
section: Added
---
- **Python API:** a BACnet/SC dial refused for the peer's chain length raises
  `BacnetTransportError` with `sc_peer_chain_refusal`, a dict of `presented`
  and `limit`; a refused reconnect has it as `ScEvent.peer_chain_refusal`
  (#2889).
