---
section: Security
---
- **Security:** On x86-64 CPUs with AVX2 but no BMI2 (some virtual
  machines), a BACnet/SC hub, listener or node died with an illegal
  instruction when a peer chose the X25519MLKEM768 key exchange, before any
  certificate check. aws-lc-rs 1.19 fixes it, FIPS builds aside: run
  `cargo update` (#2871).
