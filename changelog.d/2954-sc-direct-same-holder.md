---
section: Security
---
- **Breaking (wire):** Only the certificate that holds a direct BACnet/SC
  connection replaces it; another claiming its device UUID gets a
  duplicate-VMAC refusal. A listener drops a peer silent for the idle
  bound even while writing to it. Password throttling counts direct
  peers by certificate (#2954).
