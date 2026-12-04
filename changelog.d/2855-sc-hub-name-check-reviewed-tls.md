---
section: Security
---
- Turning the BACnet/SC hub name check off was reviewed for rustls 0.23.47
  and rustls-webpki 0.103.17: rustls checks the name after the chain and
  maps only webpki's name error to its name-mismatch verdicts, so
  accepting those skips no other check. Later releases were not reviewed
  (#2855).
