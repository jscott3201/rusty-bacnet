---
section: Security
---
- BACnet/SC sessions use a hybrid post-quantum key exchange by default, which
  protects recorded traffic against later decryption. Certificates and
  signatures stay classical until #2872. A policy is never lowered
  automatically (#2871).
