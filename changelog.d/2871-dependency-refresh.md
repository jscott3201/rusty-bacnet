---
section: Changed
---
- **Dependencies:** BACnet/SC needs aws-lc-rs 1.19, whose AWS-LC no longer
  crashes in ML-KEM on x86-64 CPUs with AVX2 but without BMI2, and
  tokio-rustls 0.26.6; rustls moves to 0.23.47 and the other dependencies to
  their newest compatible releases (#2871).
