---
section: Changed
---
- **Wire:** BACnet/SC nodes and hubs now offer the hybrid key exchanges
  X25519MLKEM768 and SecP256r1MLKEM768 ahead of the classical groups, so the
  first TLS message grows to about 1.5 kB. Peers without a hybrid connect as
  before; a hub picks the hybrid whenever a client names one (#2871).
