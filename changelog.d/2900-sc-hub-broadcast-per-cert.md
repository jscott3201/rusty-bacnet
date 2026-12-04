---
section: Changed
---
- **Breaking (wire):** A BACnet/SC hub keys each sender's broadcast budget by
  the client's verified certificate, not by the connection, so reconnects,
  parallel connections and clients sharing a certificate spend one budget and
  broadcasts it used to relay can be dropped (#2900).
