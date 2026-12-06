---
section: Security
---
- A direct BACnet/SC connection is replaced only by the certificate that
  holds it: another certificate claiming its device UUID gets the
  duplicate-VMAC refusal, on accepted and dialled connections alike. The
  password throttle counts a direct peer by its certificate, not its VMAC
  (#2954).
